//! Native ACME jobs. HTTP-01 is served by the remote VPN server.
use crate::{certificates, store::Store};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};

use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx_core::{query::query, row::Row};
use std::{path::Path, time::Duration};
use uuid::Uuid;

pub fn validate(domain: &str, email: &str) -> Result<()> {
	ensure!(
		crate::management::normalize_host(domain)? == domain
			&& domain.contains('.')
			&& domain.parse::<std::net::IpAddr>().is_err(),
		"Alan adı geçersiz."
	);
	ensure!(
		email.len() <= 254
			&& email.split('@').count() == 2
			&& email.split('@').all(|p| !p.is_empty())
			&& email.bytes().all(|b| b.is_ascii_graphic())
			&& !email.starts_with('-'),
		"E-posta geçersiz."
	);
	Ok(())
}
async fn save(
	store: &Store,
	tx: &mut sqlx_core::transaction::Transaction<'_, sqlx_postgres::Postgres>,
	tenant: Uuid,
	server: Uuid,
	config: &mut Value,
) -> Result<String> {
	let code = Uuid::new_v4().to_string();
	config["configCode"] = code.clone().into();
	query("UPDATE servers SET configuration=$3,config_code=$4 WHERE tenant_id=$1 AND id=$2")
		.bind(tenant)
		.bind(server)
		.bind(store.vault.seal(
			&serde_json::to_vec(config)?,
			&format!("{tenant}:{server}:config"),
		)?)
		.bind(&code)
		.execute(&mut **tx)
		.await?;
	Ok(code)
}
pub async fn applied(store: &Store, tenant: Uuid, server: Uuid, code: &str) -> Result<()> {
	for _ in 0..60 {
		let mut tx = store.begin(tenant).await?;
		let r = query("SELECT config_code,status FROM servers WHERE tenant_id=$1 AND id=$2")
			.bind(tenant)
			.bind(server)
			.fetch_one(&mut *tx)
			.await?;
		ensure!(
			r.get::<String, _>("config_code") == code,
			"Sunucu ayarı eşzamanlı değişti."
		);
		let status = r.get::<Option<Value>, _>("status").unwrap_or_default();
		if status["configCode"].as_str() == Some(code) {
			ensure!(
				status["configError"].is_null(),
				"Sunucu yapılandırmayı reddetti."
			);
			return Ok(());
		}
		drop(tx);
		tokio::time::sleep(Duration::from_secs(2)).await;
	}
	anyhow::bail!("Sunucu sürüm onayı zaman aşımı.")
}
// Returns true when an unrelated configuration change requires preserving the
// current HTTP-01 listener flag. The challenge token still belongs to this job.
async fn challenge(
	store: &Store,
	tenant: Uuid,
	id: Uuid,
	proof: Option<(&str, &str)>,
) -> Result<bool> {
	let mut tx = store.begin(tenant).await?;
	let job = query(
		"SELECT * FROM acme_orders WHERE tenant_id=$1 AND id=$2 AND lease_until>now() FOR UPDATE",
	)
	.bind(tenant)
	.bind(id)
	.fetch_one(&mut *tx)
	.await?;
	let server: Uuid = job.get("server_id");
	let row = query(
		"SELECT configuration,config_code FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
	)
	.bind(tenant)
	.bind(server)
	.fetch_one(&mut *tx)
	.await?;
	let mut config: Value = serde_json::from_slice(&store.vault.open(
		&row.get::<Vec<u8>, _>("configuration"),
		&format!("{tenant}:{server}:config"),
	)?)?;
	let mut preserved = false;
	let code = if let Some((token, proof)) = proof {
		ensure!(
			(16..=256).contains(&token.len())
				&& token
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
				&& proof.starts_with(&format!("{token}."))
				&& proof.len() <= 1024
				&& proof
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)),
			"HTTP-01 verisi geçersiz."
		);
		let previous = config["enableHttp01Challenge"].as_bool().unwrap_or(false);
		config["enableHttp01Challenge"] = true.into();
		let code = save(store, &mut tx, tenant, server, &mut config).await?;
		query("INSERT INTO acme_challenges(tenant_id,server_id,token,key_authorization,expires_at) VALUES($1,$2,$3,$4,now()+interval '15 minutes') ON CONFLICT(tenant_id,server_id,token) DO UPDATE SET key_authorization=$4,expires_at=now()+interval '15 minutes'")
			.bind(tenant).bind(server).bind(token).bind(proof).execute(&mut *tx).await?;
		query("UPDATE acme_orders SET challenge_previous=$3,challenge_code=$4,challenge_token=$5 WHERE tenant_id=$1 AND id=$2")
			.bind(tenant).bind(id).bind(previous).bind(&code).bind(token).execute(&mut *tx).await?;
		Some(code)
	} else {
		let Some(previous) = job.get::<Option<bool>, _>("challenge_previous") else {
			return Ok(false);
		};
		let saved: Option<String> = job.get("challenge_code");
		let code = if config["enableHttp01Challenge"].as_bool().unwrap_or(false) == previous {
			None
		} else if saved.as_deref() == Some(row.get::<String, _>("config_code").as_str()) {
			config["enableHttp01Challenge"] = previous.into();
			Some(save(store, &mut tx, tenant, server, &mut config).await?)
		} else {
			preserved = true;
			None
		};
		query("DELETE FROM acme_challenges WHERE tenant_id=$1 AND server_id=$2 AND token=$3")
			.bind(tenant)
			.bind(server)
			.bind(job.get::<Option<String>, _>("challenge_token"))
			.execute(&mut *tx)
			.await?;
		query("UPDATE acme_orders SET challenge_previous=NULL,challenge_code=NULL,challenge_token=NULL WHERE tenant_id=$1 AND id=$2")
			.bind(tenant).bind(id).execute(&mut *tx).await?;
		code
	};
	tx.commit().await?;
	if let Some(code) = code {
		applied(store, tenant, server, &code).await?;
	}
	if preserved {
		tracing::warn!(%tenant,job=%id,"HTTP-01 dinleyici ayarı eşzamanlı değişiklik nedeniyle korundu; işe ait doğrulama tokenı kaldırıldı.");
	}
	Ok(preserved)
}
struct Completed {
	renew_at: chrono::DateTime<chrono::Utc>,
	http01_preserved: bool,
}
struct Persistence<'a> {
	store: &'a Store,
	tenant: Uuid,
	id: Uuid,
	version: Uuid,
}
impl crate::acme_client::Persistence for Persistence<'_> {
	async fn save(&self, state: &crate::acme_client::State) -> Result<()> {
		let sealed = self.store.vault.seal(
			&serde_json::to_vec(state)?,
			&format!("{}:{}:acme", self.tenant, self.id),
		)?;
		let mut tx = self.store.begin(self.tenant).await?;
		let saved=query("UPDATE acme_orders SET native_state=$3 WHERE tenant_id=$1 AND id=$2 AND version=$4 AND lease_until>now()")
			.bind(self.tenant).bind(self.id).bind(sealed).bind(self.version).execute(&mut *tx).await?;
		ensure!(
			saved.rows_affected() == 1,
			"ACME iş kirası veya ayar sürümü değişti."
		);
		tx.commit().await?;
		Ok(())
	}
	async fn present(&self, token: &str, proof: &str) -> Result<()> {
		challenge(self.store, self.tenant, self.id, Some((token, proof)))
			.await
			.map(|_| ())
	}
}
async fn legacy_certificate(
	key: &Path,
	tenant: Uuid,
	id: Uuid,
	spec: &str,
) -> Result<Option<crate::acme_client::Certificate>> {
	let lineage = key
		.parent()
		.context("Anahtar dizini gerekli.")?
		.join("acme")
		.join(tenant.to_string())
		.join(id.to_string())
		.join(spec)
		.join("config/live/hoodmin");
	if !lineage.join("fullchain.pem").exists() || !lineage.join("privkey.pem").exists() {
		return Ok(None);
	}
	let chain = tokio::fs::read_to_string(lineage.join("fullchain.pem")).await?;
	let key = tokio::fs::read_to_string(lineage.join("privkey.pem")).await?;
	Ok(Some(crate::acme_client::cached(chain, key)?))
}
async fn run(
	store: &Store,
	tenant: Uuid,
	id: Uuid,
	key: &Path,
	transport: crate::acme_client::Transport,
) -> Result<Completed> {
	use crate::acme_client::Persistence as _;
	// Recover a challenge left by a stopped worker before resuming the ACME order.
	let initial_preserved = challenge(store, tenant, id, None).await?;
	let mut tx = store.begin(tenant).await?;
	let job=query("SELECT server_id,domain,email,staging,version,native_state FROM acme_orders WHERE tenant_id=$1 AND id=$2")
		.bind(tenant).bind(id).fetch_one(&mut *tx).await?;
	drop(tx);
	let server: Uuid = job.get("server_id");
	let domain: String = job.get("domain");
	let email: String = job.get("email");
	let staging: bool = job.get("staging");
	validate(&domain, &email)?;
	let spec = format!(
		"{:x}",
		Sha256::digest(format!("{domain}:{email}:{staging}").as_bytes())
	);
	let persistence = Persistence {
		store,
		tenant,
		id,
		version: job.get("version"),
	};
	let mut state = match job.get::<Option<Vec<u8>>, _>("native_state") {
		Some(bytes) => {
			serde_json::from_slice(&store.vault.open(&bytes, &format!("{tenant}:{id}:acme"))?)
				.map_err(|_| anyhow::anyhow!("Şifreli ACME durumu okunamadı."))?
		}
		None => crate::acme_client::State::default(),
	};
	if state.spec.is_empty()
		&& let Some(certificate) = legacy_certificate(key, tenant, id, &spec).await?
	{
		state.spec = spec.clone();
		state.certificate = Some(certificate);
		persistence.save(&state).await?;
	}
	let directory = if staging {
		instant_acme::LetsEncrypt::Staging.url()
	} else {
		instant_acme::LetsEncrypt::Production.url()
	};
	let certificate = crate::acme_client::ensure_certificate(
		&mut state,
		&persistence,
		transport,
		directory,
		&domain,
		&email,
		&spec,
	)
	.await?;
	let mut completed =
		apply_certificate(store, tenant, id, server, &domain, staging, &certificate).await?;
	completed.http01_preserved |= initial_preserved;
	Ok(completed)
}
async fn apply_certificate(
	store: &Store,
	tenant: Uuid,
	id: Uuid,
	server: Uuid,
	domain: &str,
	staging: bool,
	certificate: &crate::acme_client::Certificate,
) -> Result<Completed> {
	// Restore HTTP-01 before changing the configuration code for the PFX. Our
	// own certificate update must never be mistaken for a concurrent edit.
	let http01_preserved = challenge(store, tenant, id, None).await?;
	let mut chain = openssl::x509::X509::stack_from_pem(certificate.chain.as_bytes())?;
	ensure!(!chain.is_empty(), "ACME sertifika zinciri boş.");
	let cert = chain.remove(0);
	let private = openssl::pkey::PKey::private_key_from_pem(certificate.key.as_bytes())?;
	let public = cert.public_key()?;
	ensure!(private.public_eq(&public), "Sertifika anahtarı uyuşmuyor.");
	let mut ca = openssl::stack::Stack::new()?;
	for cert in chain {
		ca.push(cert)?;
	}
	if !staging {
		let mut trust = openssl::x509::store::X509StoreBuilder::new()?;
		trust.set_default_paths()?;
		ensure!(
			openssl::x509::X509StoreContext::new()?.init(
				&trust.build(),
				&cert,
				&ca,
				|context| context.verify_cert()
			)?,
			"CA zinciri doğrulanamadı."
		);
	}
	let mut builder = openssl::pkcs12::Pkcs12::builder();
	builder.name(domain).pkey(&private).cert(&cert).ca(ca);
	let (value, hash) =
		certificates::import_pfx(&STANDARD.encode(builder.build2("")?.to_der()?), "", domain)?;
	ensure!(
		certificates::dns_name(&value).as_deref() == Some(domain),
		"Sertifika alan adı uyuşmuyor."
	);
	if !staging {
		let mut tx = store.begin(tenant).await?;
		let row = query(
			"SELECT configuration,config_code FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
		)
		.bind(tenant)
		.bind(server)
		.fetch_one(&mut *tx)
		.await?;
		let mut config: Value = serde_json::from_slice(&store.vault.open(
			&row.get::<Vec<u8>, _>("configuration"),
			&format!("{tenant}:{server}:config"),
		)?)?;
		let code = if config["publicServerToken"]["ch"].as_str() == Some(&hash) {
			row.get::<String, _>("config_code")
		} else {
			certificates::attach(&mut config, value, &hash, true)?;
			save(store, &mut tx, tenant, server, &mut config).await?
		};
		tx.commit().await?;
		applied(store, tenant, server, &code).await?;
	}
	let epoch = openssl::asn1::Asn1Time::from_unix(0)?;
	let delta = epoch.diff(cert.not_after())?;
	let expiration =
		chrono::DateTime::from_timestamp(i64::from(delta.days) * 86400 + i64::from(delta.secs), 0)
			.context("Sertifika bitişi okunamadı.")?;
	let mut tx = store.begin(tenant).await?;
	query("UPDATE acme_orders SET expires_at=$3,last_success=now() WHERE tenant_id=$1 AND id=$2")
		.bind(tenant)
		.bind(id)
		.bind(expiration)
		.execute(&mut *tx)
		.await?;
	tx.commit().await?;
	Ok(Completed {
		renew_at: certificate.renew_at,
		http01_preserved,
	})
}
pub async fn worker(store: Store, key: std::path::PathBuf) {
	let mut tick = tokio::time::interval(Duration::from_secs(5));
	loop {
		tick.tick().await;
		let Ok(rows) = query("SELECT tenant_id,id FROM hoodmin_due_acme()")
			.fetch_all(&store.pool)
			.await
		else {
			continue;
		};
		for row in rows {
			if execute(&store, row.get("tenant_id"), row.get("id"), &key)
				.await
				.is_err()
			{
				tracing::warn!("ACME görevinin veritabanı işlemi tamamlanamadı.");
			}
		}
	}
}
async fn execute(store: &Store, tenant: Uuid, id: Uuid, key: &Path) -> Result<()> {
	let transport = crate::acme_client::Transport::new()?;
	let mut tx = store.begin(tenant).await?;
	let row=query("UPDATE acme_orders SET status='Running',message='',last_attempt=now(),lease_until=now()+interval '20 minutes' WHERE tenant_id=$1 AND id=$2 AND enabled AND next_due<=now() AND (lease_until IS NULL OR lease_until<now()) RETURNING staging").bind(tenant).bind(id).fetch_optional(&mut *tx).await?;
	let Some(row) = row else { return Ok(()) };
	let staging: bool = row.get("staging");
	tx.commit().await?;
	perform(store, tenant, id, key, staging, transport).await
}
async fn perform(
	store: &Store,
	tenant: Uuid,
	id: Uuid,
	key: &Path,
	staging: bool,
	transport: crate::acme_client::Transport,
) -> Result<()> {
	let result = tokio::time::timeout(
		Duration::from_secs(720),
		run(store, tenant, id, key, transport.clone()),
	)
	.await
	.map_err(|_| anyhow::anyhow!("ACME işlemi zaman aşımına uğradı."))
	.and_then(|result| result);
	let cleaned = challenge(store, tenant, id, None).await;
	let result = result.and_then(|mut completed| {
		cleaned.map(|preserved| {
			completed.http01_preserved |= preserved;
			completed
		})
	});
	let mut next = chrono::Utc::now() + chrono::Duration::hours(12);
	let (status, message) = match result {
		Ok(completed) => {
			next = next.min(
				completed
					.renew_at
					.max(chrono::Utc::now() + chrono::Duration::minutes(5)),
			);
			(
				if staging { "Validated" } else { "Succeeded" },
				if completed.http01_preserved {
					"Tamamlandı. Eşzamanlı değişiklik nedeniyle HTTP-01 dinleyici ayarı korundu."
				} else {
					"Tamamlandı."
				}
				.to_owned(),
			)
		}
		Err(error) => {
			tracing::warn!(%tenant, job=%id, error=%format!("{error:#}"), "ACME sertifika işlemi tamamlanamadı.");
			if let Some(retry_at) = transport.retry_at() {
				next = next.max(retry_at);
			}
			("Failed", "Otomatik sertifika işlemi tamamlanamadı. Sunucu günlüğünü ve HTTP-01 erişimini denetleyin.".to_owned())
		}
	};
	let mut tx = store.begin(tenant).await?;
	query("UPDATE acme_orders SET status=$3,message=$4,lease_until=NULL,next_due=$5 WHERE tenant_id=$1 AND id=$2").bind(tenant).bind(id).bind(status).bind(message).bind(next).execute(&mut *tx).await?;
	tx.commit().await?;
	Ok(())
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn acme_domain_and_contact_are_bounded() {
		assert!(validate("vpn.example.com", "vpn@example.com").is_ok());
		for d in [
			"127.0.0.1",
			"*.example.com",
			"localhost",
			"example.com/arg",
			"-bad.example.com",
			"EXAMPLE.COM",
		] {
			assert!(validate(d, "a@b.com").is_err());
		}
		assert!(validate("vpn.example.com", "a\n@b.com").is_err());
	}
	#[tokio::test]
	#[ignore = "Runs only inside test_runtime_cli.py's disposable PostgreSQL fixture"]
	async fn database_checkpoint_lease_tenant_and_rotation() -> Result<()> {
		use crate::acme_client::Persistence as _;
		let settings =
			crate::config::Settings::load(Path::new(&std::env::var("HOODMIN_QA_CONFIG")?))?;
		let pool = crate::config::pool(settings.db()?).await?;
		let vault = crate::rotation::bind(&pool, settings.vault()?).await?;
		let store = Store { pool, vault };
		let (tenant, server, id, version) = (
			Uuid::new_v4(),
			Uuid::new_v4(),
			Uuid::new_v4(),
			Uuid::new_v4(),
		);
		let mut tx = store.begin(tenant).await?;
		query("INSERT INTO tenants(id,name) VALUES($1,'Native ACME QA')")
			.bind(tenant)
			.execute(&mut *tx)
			.await?;
		query("INSERT INTO servers(tenant_id,id,name,credential_hash,configuration,config_code) VALUES($1,$2,'ACME QA',$3,$4,'QA')")
			.bind(tenant).bind(server).bind(vec![0u8;32]).bind(store.vault.seal(b"{}", &format!("{tenant}:{server}:config"))?).execute(&mut *tx).await?;
		query("INSERT INTO acme_orders(tenant_id,id,server_id,domain,email,version,enabled,lease_until) VALUES($1,$2,$3,'localhost','qa@example.test',$4,false,now()+interval '1 hour')")
			.bind(tenant).bind(id).bind(server).bind(version).execute(&mut *tx).await?;
		tx.commit().await?;
		let persistence = Persistence {
			store: &store,
			tenant,
			id,
			version,
		};
		let state: crate::acme_client::State = serde_json::from_value(
			serde_json::json!({"spec":"QA durable secret", "pending":{"url":"https://localhost/order/1","key":"QA private key"}}),
		)?;
		persistence.save(&state).await?;
		let mut tx = store.begin(tenant).await?;
		let row = query("SELECT native_state FROM acme_orders WHERE tenant_id=$1 AND id=$2")
			.bind(tenant)
			.bind(id)
			.fetch_one(&mut *tx)
			.await?;
		let cipher: Vec<u8> = row.get("native_state");
		assert!(!cipher.windows(14).any(|bytes| bytes == b"QA private key"));
		assert!(
			store
				.vault
				.open(&cipher, &format!("{}:{id}:acme", Uuid::new_v4()))
				.is_err()
		);
		let restored: crate::acme_client::State =
			serde_json::from_slice(&store.vault.open(&cipher, &format!("{tenant}:{id}:acme"))?)?;
		assert_eq!(restored.spec, state.spec);
		query("UPDATE acme_orders SET lease_until=NULL WHERE tenant_id=$1 AND id=$2")
			.bind(tenant)
			.bind(id)
			.execute(&mut *tx)
			.await?;
		tx.commit().await?;
		assert!(persistence.save(&state).await.is_err());
		let mut tx = store.begin(Uuid::new_v4()).await?;
		assert!(
			query("SELECT native_state FROM acme_orders WHERE id=$1")
				.bind(id)
				.fetch_optional(&mut *tx)
				.await?
				.is_none()
		);
		drop(tx);
		crate::rotation::run(
			&settings,
			crate::rotation::Action::Rotate { confirmed: true },
			false,
		)
		.await?;
		let vault = crate::rotation::bind(&store.pool, settings.vault()?).await?;
		assert_ne!(store.vault.id(), vault.id());
		let renewed = Store {
			pool: store.pool.clone(),
			vault,
		};
		let mut tx = renewed.begin(tenant).await?;
		let cipher: Vec<u8> =
			query("SELECT native_state FROM acme_orders WHERE tenant_id=$1 AND id=$2")
				.bind(tenant)
				.bind(id)
				.fetch_one(&mut *tx)
				.await?
				.get("native_state");
		assert_eq!(
			renewed
				.vault
				.open(&cipher, &format!("{tenant}:{id}:acme"))?,
			serde_json::to_vec(&state)?
		);
		for (table, column, value) in [
			("acme_orders", "id", id),
			("servers", "id", server),
			("tenants", "id", tenant),
		] {
			query(&format!("DELETE FROM {table} WHERE {column}=$1"))
				.bind(value)
				.execute(&mut *tx)
				.await?;
		}
		tx.commit().await?;
		Ok(())
	}
}

#[cfg(test)]
#[path = "acme_regression_tests.rs"]
mod regression;
