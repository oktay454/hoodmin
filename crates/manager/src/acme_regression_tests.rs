//! Post-issuance integration: real TLS verification, PFX, PostgreSQL and config acknowledgements.
use super::*;
use openssl::{
	asn1::Asn1Time,
	bn::BigNum,
	hash::MessageDigest,
	pkey::PKey,
	rsa::Rsa,
	stack::Stack,
	x509::{
		X509, X509NameBuilder,
		extension::{ExtendedKeyUsage, SubjectAlternativeName},
	},
};

#[tokio::test]
#[ignore = "Only inside the isolated runtime PostgreSQL/TLS fixture"]
async fn certificate_cleanup_restores_before_apply_and_recovers_old_jobs() -> Result<()> {
	let settings = crate::config::Settings::load(Path::new(&std::env::var("HOODMIN_QA_CONFIG")?))?;
	let pool = crate::config::pool(settings.db()?).await?;
	let vault = crate::rotation::bind(&pool, settings.vault()?).await?;
	let store = Store { pool, vault };
	let work = std::path::PathBuf::from(std::env::var("HOODMIN_QA_WORK")?);
	let ca = X509::from_pem(&std::fs::read(work.join("tls/ca.crt"))?)?;
	let ca_key = PKey::private_key_from_pem(&std::fs::read(work.join("tls/ca.key"))?)?;
	let key = PKey::from_rsa(Rsa::generate(2048)?)?;
	let domain = "vpn.example.test";
	let mut subject = X509NameBuilder::new()?;
	subject.append_entry_by_text("CN", domain)?;
	let mut leaf = X509::builder()?;
	leaf.set_version(2)?;
	let serial = BigNum::from_u32(1234)?.to_asn1_integer()?;
	leaf.set_serial_number(&serial)?;
	leaf.set_subject_name(&subject.build())?;
	leaf.set_issuer_name(ca.subject_name())?;
	leaf.set_pubkey(&key)?;
	let before = Asn1Time::days_from_now(0)?;
	let after = Asn1Time::days_from_now(30)?;
	leaf.set_not_before(&before)?;
	leaf.set_not_after(&after)?;
	leaf.append_extension(
		SubjectAlternativeName::new()
			.dns(domain)
			.build(&leaf.x509v3_context(Some(&ca), None))?,
	)?;
	leaf.append_extension(ExtendedKeyUsage::new().server_auth().build()?)?;
	leaf.sign(&ca_key, MessageDigest::sha256())?;
	let leaf = leaf.build();
	let chain = String::from_utf8([leaf.to_pem()?, ca.to_pem()?].concat())?;
	let certificate =
		crate::acme_client::cached(chain, String::from_utf8(key.private_key_to_pem_pkcs8()?)?)?;
	let (tenant, server, id) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
	let mut original = crate::management::make_config(domain, 443)?;
	original["configCode"] = "initial".into();
	let mut tx = store.begin(tenant).await?;
	query("INSERT INTO tenants(id,name) VALUES($1,'ACME cleanup QA')")
		.bind(tenant)
		.execute(&mut *tx)
		.await?;
	query("INSERT INTO servers(tenant_id,id,name,credential_hash,configuration,config_code) VALUES($1,$2,'Cleanup QA',$3,$4,'initial')")
		.bind(tenant).bind(server).bind(vec![0u8;32]).bind(store.vault.seal(&serde_json::to_vec(&original)?,&format!("{tenant}:{server}:config"))?).execute(&mut *tx).await?;
	query("INSERT INTO acme_orders(tenant_id,id,server_id,domain,email,staging,enabled,lease_until) VALUES($1,$2,$3,$4,'qa@example.test',false,false,now()+interval '1 hour')")
		.bind(tenant).bind(id).bind(server).bind(domain).execute(&mut *tx).await?;
	tx.commit().await?;
	let ack_store = store.clone();
	let ack = tokio::spawn(async move {
		loop {
			let mut tx = ack_store.begin(tenant).await.unwrap();
			query("UPDATE servers SET status=jsonb_build_object('configCode',config_code) WHERE tenant_id=$1 AND id=$2")
				.bind(tenant).bind(server).execute(&mut *tx).await.unwrap();
			tx.commit().await.unwrap();
			tokio::time::sleep(Duration::from_millis(20)).await;
		}
	});
	// A completed ACME validation leaves HTTP-01 enabled. Applying the new PFX
	// must first restore the listener and remove this job's challenge.
	challenge(
		&store,
		tenant,
		id,
		Some(("0123456789abcdef", "0123456789abcdef.proof")),
	)
	.await?;
	let completed =
		apply_certificate(&store, tenant, id, server, domain, false, &certificate).await?;
	assert!(!completed.http01_preserved);
	assert!(!challenge(&store, tenant, id, None).await?);
	let mut tx = store.begin(tenant).await?;
	let row = query("SELECT configuration FROM servers WHERE tenant_id=$1 AND id=$2")
		.bind(tenant)
		.bind(server)
		.fetch_one(&mut *tx)
		.await?;
	let current: Value = serde_json::from_slice(&store.vault.open(
		&row.get::<Vec<u8>, _>("configuration"),
		&format!("{tenant}:{server}:config"),
	)?)?;
	assert_eq!(current["enableHttp01Challenge"], false);
	assert!(!certificates::describe(&current).is_empty());
	assert_eq!(
		query(
			"SELECT challenge_previous,last_success FROM acme_orders WHERE tenant_id=$1 AND id=$2"
		)
		.bind(tenant)
		.bind(id)
		.fetch_one(&mut *tx)
		.await?
		.get::<Option<bool>, _>("challenge_previous"),
		None
	);
	save(&store, &mut tx, tenant, server, &mut original).await?;
	tx.commit().await?;
	// Reproduce the old sequence: PFX applied before cleanup, then job marked
	// failed. Retrying uses the cached certificate, without a new CA order.
	challenge(
		&store,
		tenant,
		id,
		Some(("fedcba9876543210", "fedcba9876543210.proof")),
	)
	.await?;
	let mut tx = store.begin(tenant).await?;
	let row = query("SELECT configuration FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
		.bind(tenant)
		.bind(server)
		.fetch_one(&mut *tx)
		.await?;
	let mut current: Value = serde_json::from_slice(&store.vault.open(
		&row.get::<Vec<u8>, _>("configuration"),
		&format!("{tenant}:{server}:config"),
	)?)?;
	let mut ca_chain = Stack::new()?;
	ca_chain.push(ca)?;
	let mut builder = openssl::pkcs12::Pkcs12::builder();
	builder.name(domain).pkey(&key).cert(&leaf).ca(ca_chain);
	let (value, hash) =
		certificates::import_pfx(&STANDARD.encode(builder.build2("")?.to_der()?), "", domain)?;
	certificates::attach(&mut current, value, &hash, true)?;
	current["updateStatusInterval"] = "00:00:21".into();
	save(&store, &mut tx, tenant, server, &mut current).await?;
	let spec = format!(
		"{:x}",
		Sha256::digest(format!("{domain}:qa@example.test:false").as_bytes())
	);
	let state = serde_json::json!({"spec":spec,"certificate":certificate});
	let sealed = store
		.vault
		.seal(&serde_json::to_vec(&state)?, &format!("{tenant}:{id}:acme"))?;
	query("UPDATE acme_orders SET native_state=$3,status='Failed',last_attempt=now(),last_success=now() WHERE tenant_id=$1 AND id=$2")
		.bind(tenant).bind(id).bind(sealed).execute(&mut *tx).await?;
	query("INSERT INTO acme_challenges VALUES($1,$2,'unrelated-token-0123','unrelated-token-0123.proof',now()+interval '1 hour')")
		.bind(tenant).bind(server).execute(&mut *tx).await?;
	tx.commit().await?;
	perform(
		&store,
		tenant,
		id,
		&settings.master_key_file,
		false,
		crate::acme_client::Transport::new()?,
	)
	.await?;
	let mut tx = store.begin(tenant).await?;
	let job=query("SELECT status,message,challenge_previous,last_success FROM acme_orders WHERE tenant_id=$1 AND id=$2").bind(tenant).bind(id).fetch_one(&mut *tx).await?;
	assert_eq!(job.get::<String, _>("status"), "Succeeded");
	assert!(job.get::<String, _>("message").contains("korundu"));
	assert!(
		job.get::<Option<chrono::DateTime<chrono::Utc>>, _>("last_success")
			.is_some()
	);
	assert_eq!(job.get::<Option<bool>, _>("challenge_previous"), None);
	let config: Vec<u8> = query("SELECT configuration FROM servers WHERE tenant_id=$1 AND id=$2")
		.bind(tenant)
		.bind(server)
		.fetch_one(&mut *tx)
		.await?
		.get("configuration");
	let config: Value = serde_json::from_slice(
		&store
			.vault
			.open(&config, &format!("{tenant}:{server}:config"))?,
	)?;
	assert_eq!(config["publicServerToken"]["ch"], hash);
	assert_eq!(config["updateStatusInterval"], "00:00:21");
	assert_eq!(config["enableHttp01Challenge"], true);
	let tokens = query("SELECT token FROM acme_challenges WHERE tenant_id=$1 AND server_id=$2")
		.bind(tenant)
		.bind(server)
		.fetch_all(&mut *tx)
		.await?;
	assert_eq!(tokens.len(), 1);
	assert_eq!(tokens[0].get::<String, _>("token"), "unrelated-token-0123");
	drop(tx);
	ack.abort();
	let _ = ack.await;
	let mut tx = store.begin(tenant).await?;
	query("SELECT id FROM tenants WHERE id=$1 FOR UPDATE")
		.bind(tenant)
		.fetch_one(&mut *tx)
		.await?;
	query("DELETE FROM notification_states WHERE tenant_id=$1")
		.bind(tenant)
		.execute(&mut *tx)
		.await?;
	query("DELETE FROM acme_challenges WHERE tenant_id=$1")
		.bind(tenant)
		.execute(&mut *tx)
		.await?;
	query("DELETE FROM acme_orders WHERE tenant_id=$1")
		.bind(tenant)
		.execute(&mut *tx)
		.await?;
	query("DELETE FROM servers WHERE tenant_id=$1")
		.bind(tenant)
		.execute(&mut *tx)
		.await?;
	query("DELETE FROM tenants WHERE id=$1")
		.bind(tenant)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(())
}
