//! Independent protocol tests use a local Pebble CA; production CA URLs stay fixed.
use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Memory {
	checkpoint: Mutex<Vec<u8>>,
	interrupt: Mutex<bool>,
	fail_finish: Mutex<bool>,
	presentations: Mutex<usize>,
}
impl Persistence for Memory {
	async fn save(&self, state: &State) -> Result<()> {
		if state.certificate.is_some()
			&& state.pending.is_none()
			&& *self.fail_finish.lock().unwrap()
		{
			anyhow::bail!("QA interrupted after CA issuance");
		}
		*self.checkpoint.lock().unwrap() = serde_json::to_vec(state)?;
		Ok(())
	}
	async fn present(&self, token: &str, proof: &str) -> Result<()> {
		if *self.interrupt.lock().unwrap() {
			anyhow::bail!("QA interrupted before challenge publication");
		}
		*self.presentations.lock().unwrap() += 1;
		let origin = std::env::var("HOODMIN_QA_CHALLENGE")?;
		reqwest::Client::new()
			.post(format!("{origin}/qa-present"))
			.json(&serde_json::json!({"token":token,"proof":proof}))
			.send()
			.await?
			.error_for_status()?;
		Ok(())
	}
}
fn restore(memory: &Memory) -> State {
	serde_json::from_slice(&memory.checkpoint.lock().unwrap()).unwrap()
}
#[test]
fn csr_has_verified_signature_and_exact_dns_identifier() {
	let key = private_key().unwrap();
	let request = X509Req::from_der(&csr("vpn.example.test", &key).unwrap()).unwrap();
	assert!(request.verify(&request.public_key().unwrap()).unwrap());
	assert!(csr("vpn.example.test", "not a key").is_err());
	assert!(request.extensions().unwrap().iter().any(|e| {
		e.to_der()
			.unwrap()
			.windows(16)
			.any(|b| b == b"vpn.example.test")
	}));
}
#[tokio::test]
async fn migrated_certificate_is_cached_without_creating_an_account() {
	let mut state = State {
		spec: "migration".into(),
		certificate: Some(Certificate {
			can_replace: false,
			chain: "previous-chain".into(),
			key: "previous-key".into(),
			renew_at: Utc::now() + chrono::Duration::days(10),
			ari_window: None,
			ari_check: None,
		}),
		..Default::default()
	};
	let cert = ensure_certificate(
		&mut state,
		&Memory::default(),
		Transport::new().unwrap(),
		"https://127.0.0.1:1/directory",
		"vpn.example.test",
		"vpn@example.test",
		"migration",
	)
	.await
	.unwrap();
	assert_eq!(cert.chain, "previous-chain");
	assert!(state.accounts.is_empty());
}
#[tokio::test]
async fn production_transport_rejects_plain_http() {
	let client = Transport::new().unwrap();
	let request = Request::builder()
		.uri("http://127.0.0.1:1/directory")
		.body(BodyWrapper::from(Vec::new()))
		.unwrap();
	assert!(client.request(request).await.is_err());
}
#[tokio::test]
#[ignore = "Run tests/test_native_acme.py on the isolated Debian QA machine"]
async fn pebble_issuance_restart_cache_renewal_and_contact_update() {
	let pem = std::fs::read(std::env::var("HOODMIN_QA_ACME_ROOT").unwrap()).unwrap();
	let transport = Transport {
		client: reqwest::Client::builder()
			.https_only(true)
			.redirect(reqwest::redirect::Policy::none())
			.add_root_certificate(reqwest::Certificate::from_pem(&pem).unwrap())
			.timeout(Duration::from_secs(10))
			.build()
			.unwrap(),
		retry_at: Arc::new(AtomicI64::new(0)),
	};
	let directory = std::env::var("HOODMIN_QA_ACME_DIRECTORY").unwrap();
	let memory = Memory::default();
	*memory.interrupt.lock().unwrap() = true;
	let mut state = State::default();
	assert!(
		ensure_certificate(
			&mut state,
			&memory,
			transport.clone(),
			&directory,
			"localhost",
			"qa@example.test",
			"one"
		)
		.await
		.is_err()
	);
	let saved = restore(&memory);
	assert_eq!(saved.accounts.len(), 1);
	assert!(saved.pending.is_some());
	let account = saved.accounts[&directory].credentials.clone();
	let pending = saved.pending.as_ref().unwrap().url.clone();
	let key = saved.pending.as_ref().unwrap().key.clone();
	*memory.interrupt.lock().unwrap() = false;
	state = saved;
	*memory.fail_finish.lock().unwrap() = true;
	assert!(
		ensure_certificate(
			&mut state,
			&memory,
			transport.clone(),
			&directory,
			"localhost",
			"qa@example.test",
			"one"
		)
		.await
		.is_err()
	);
	let issued_chain = state.certificate.as_ref().unwrap().chain.clone();
	assert!(restore(&memory).pending.is_some());
	*memory.fail_finish.lock().unwrap() = false;
	state = restore(&memory);
	let cert = ensure_certificate(
		&mut state,
		&memory,
		transport.clone(),
		&directory,
		"localhost",
		"qa@example.test",
		"one",
	)
	.await
	.unwrap();
	assert_eq!(cert.chain, issued_chain);
	assert_eq!(cert.key, key);
	assert!(state.pending.is_none());
	assert_eq!(state.accounts[&directory].credentials, account);
	assert_eq!(*memory.presentations.lock().unwrap(), 1);
	assert!(cert.ari_window.is_some(), "Pebble ARI must be used");
	let (start, end) = cert.ari_window.unwrap();
	assert!((start..end).contains(&cert.renew_at.timestamp()));
	assert!(!pending.is_empty());
	let cache = ensure_certificate(
		&mut restore(&memory),
		&memory,
		transport.clone(),
		&directory,
		"localhost",
		"qa@example.test",
		"one",
	)
	.await
	.unwrap();
	assert_eq!(cache.chain, cert.chain);
	assert_eq!(*memory.presentations.lock().unwrap(), 1);
	state = restore(&memory);
	state.certificate.as_mut().unwrap().renew_at = Utc::now() - chrono::Duration::seconds(1);
	state.certificate.as_mut().unwrap().ari_check = Some(Utc::now() + chrono::Duration::hours(1));
	let renewed = ensure_certificate(
		&mut state,
		&memory,
		transport.clone(),
		&directory,
		"localhost",
		"new@example.test",
		"one",
	)
	.await
	.unwrap();
	assert_ne!(renewed.key, cert.key);
	assert_ne!(renewed.chain, cert.chain);
	assert_eq!(state.accounts[&directory].credentials, account);
	assert_eq!(state.accounts[&directory].email, "new@example.test");
	assert!(
		cached(renewed.chain.clone(), cert.key).is_err(),
		"Mismatched private key rejected"
	);
	let leaf = X509::from_pem(renewed.chain.as_bytes()).unwrap();
	let mut pfx = openssl::pkcs12::Pkcs12::builder();
	pfx.name("localhost")
		.pkey(&PKey::private_key_from_pem(renewed.key.as_bytes()).unwrap())
		.cert(&leaf);
	use base64::Engine;
	let value =
		base64::engine::general_purpose::STANDARD.encode(pfx.build2("").unwrap().to_der().unwrap());
	assert!(crate::certificates::import_pfx(&value, "", "localhost").is_ok());
	// A retained Certbot certificate belongs to another account. Renewal must
	// omit ARI `replaces`, while keeping ordinary ARI scheduling available.
	state.accounts.clear();
	state.certificate.as_mut().unwrap().can_replace = false;
	state.certificate.as_mut().unwrap().renew_at = Utc::now() - chrono::Duration::seconds(1);
	state.certificate.as_mut().unwrap().ari_check = Some(Utc::now() + chrono::Duration::hours(1));
	let migrated = ensure_certificate(
		&mut state,
		&memory,
		transport.clone(),
		&directory,
		"localhost",
		"qa@example.test",
		"one",
	)
	.await
	.unwrap();
	assert_ne!(migrated.chain, renewed.chain);
	let migrated_account = state.accounts[&directory].credentials.clone();
	assert_ne!(migrated_account, account);
	assert!(
		ensure_certificate(
			&mut state,
			&memory,
			transport,
			&directory,
			"blocked-domain.example",
			"qa@example.test",
			"blocked"
		)
		.await
		.is_err()
	);
	assert_eq!(state.accounts[&directory].credentials, migrated_account);
}

#[tokio::test]
async fn bounded_transport_honors_retry_after_and_limits_response_size() {
	use axum::{Router, routing::any};
	let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
	let address = listener.local_addr().unwrap();
	let router = Router::new()
		.route(
			"/limit",
			any(|| async {
				(
					axum::http::StatusCode::TOO_MANY_REQUESTS,
					[("retry-after", "86400")],
					"{}",
				)
			}),
		)
		.route("/large", any(|| async { vec![b'x'; 1024 * 1024 + 1] }));
	let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
	let transport = Transport {
		client: reqwest::Client::new(),
		retry_at: Arc::new(AtomicI64::new(0)),
	};
	let request = |path: &str| {
		Request::builder()
			.uri(format!("http://{address}{path}"))
			.body(BodyWrapper::from(Vec::new()))
			.unwrap()
	};
	transport.request(request("/limit")).await.unwrap();
	assert!(transport.retry_at().unwrap() > Utc::now() + chrono::Duration::hours(23));
	assert!(transport.request(request("/large")).await.is_err());
	server.abort();
}
