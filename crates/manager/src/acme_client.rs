//! Native ACME protocol, bounded HTTP transport and durable issuance checkpoints.
use anyhow::{Context, Result, ensure};
use axum::{
	body::Bytes,
	http::{Request, Response},
};
use chrono::{DateTime, Utc};
use http_body_util::{BodyExt, Full};
use instant_acme::{
	Account, AuthorizationStatus, BodyWrapper, BytesResponse, CertificateIdentifier, ChallengeType,
	HttpClient, Identifier, NewAccount, NewOrder, OrderStatus, RetryPolicy,
};
use openssl::{
	asn1::{Asn1Time, Asn1TimeRef},
	hash::MessageDigest,
	pkey::PKey,
	rsa::Rsa,
	stack::Stack,
	x509::{X509, X509NameBuilder, X509Req, extension::SubjectAlternativeName},
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
	collections::BTreeMap,
	future::Future,
	pin::Pin,
	sync::{
		Arc,
		atomic::{AtomicI64, Ordering},
	},
	time::Duration,
};

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct State {
	#[serde(default)]
	accounts: BTreeMap<String, AccountState>,
	pub spec: String,
	pending: Option<Pending>,
	pub certificate: Option<Certificate>,
}
#[derive(Serialize, Deserialize)]
struct AccountState {
	email: String,
	credentials: Value,
}
#[derive(Serialize, Deserialize)]
struct Pending {
	url: String,
	key: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Certificate {
	pub chain: String,
	pub key: String,
	pub renew_at: DateTime<Utc>,
	#[serde(default)]
	can_replace: bool,
	#[serde(default)]
	ari_window: Option<(i64, i64)>,
	#[serde(default)]
	ari_check: Option<DateTime<Utc>>,
}
pub(crate) trait Persistence: Sync {
	fn save(&self, state: &State) -> impl Future<Output = Result<()>> + Send;
	fn present(&self, token: &str, proof: &str) -> impl Future<Output = Result<()>> + Send;
}
#[derive(Clone)]
pub(crate) struct Transport {
	client: reqwest::Client,
	retry_at: Arc<AtomicI64>,
}
impl Transport {
	pub fn new() -> Result<Self> {
		Ok(Self {
			retry_at: Arc::new(AtomicI64::new(0)),
			client: reqwest::Client::builder()
				.https_only(true)
				.redirect(reqwest::redirect::Policy::none())
				.connect_timeout(Duration::from_secs(10))
				.timeout(Duration::from_secs(30))
				.build()?,
		})
	}
}
impl Transport {
	pub fn retry_at(&self) -> Option<DateTime<Utc>> {
		DateTime::from_timestamp(self.retry_at.load(Ordering::Relaxed), 0)
			.filter(|time| *time > Utc::now())
	}
}
impl HttpClient for Transport {
	fn request(
		&self,
		request: Request<BodyWrapper<Bytes>>,
	) -> Pin<Box<dyn Future<Output = std::result::Result<BytesResponse, instant_acme::Error>> + Send>>
	{
		let client = self.client.clone();
		let retry_at = self.retry_at.clone();
		Box::pin(async move {
			let result = async {
				let (parts, body) = request.into_parts();
				let body = body.collect().await?.to_bytes();
				let mut response = client
					.request(parts.method, parts.uri.to_string())
					.headers(parts.headers)
					.body(body)
					.send()
					.await?;
				if matches!(response.status().as_u16(), 429 | 503)
					&& let Some(value) = response
						.headers()
						.get("retry-after")
						.and_then(|value| value.to_str().ok())
				{
					let now = Utc::now();
					let time = value
						.parse::<u32>()
						.ok()
						.map(|seconds| now + chrono::Duration::seconds(i64::from(seconds)))
						.or_else(|| {
							DateTime::parse_from_rfc2822(value)
								.ok()
								.map(|time| time.with_timezone(&Utc))
						});
					if let Some(time) = time {
						retry_at.fetch_max(time.timestamp(), Ordering::Relaxed);
					}
				}
				let mut output = Response::builder().status(response.status());
				*output
					.headers_mut()
					.context("ACME yanıt başlıkları eksik.")? = response.headers().clone();
				let mut bytes = Vec::new();
				while let Some(chunk) = response.chunk().await? {
					ensure!(
						bytes.len() + chunk.len() <= 1024 * 1024,
						"ACME yanıtı çok büyük."
					);
					bytes.extend_from_slice(&chunk);
				}
				Ok::<_, anyhow::Error>(BytesResponse::from(
					output.body(Full::new(Bytes::from(bytes)))?,
				))
			}
			.await;
			result.map_err(|error| instant_acme::Error::Other(error.into_boxed_dyn_error()))
		})
	}
}
fn date(value: &Asn1TimeRef) -> Result<DateTime<Utc>> {
	let epoch = Asn1Time::from_unix(0)?;
	let delta = epoch.diff(value)?;
	DateTime::from_timestamp(i64::from(delta.days) * 86400 + i64::from(delta.secs), 0)
		.context("Sertifika zamanı okunamadı.")
}
pub(crate) fn cached(chain: String, key: String) -> Result<Certificate> {
	let cert = X509::from_pem(chain.as_bytes())?;
	let public = cert.public_key()?;
	ensure!(
		PKey::private_key_from_pem(key.as_bytes())?.public_eq(&public),
		"Sertifika anahtarı uyuşmuyor."
	);
	let start = date(cert.not_before())?;
	let end = date(cert.not_after())?;
	ensure!(end > start, "Sertifika geçerlilik aralığı uygun değil.");
	Ok(Certificate {
		chain,
		key,
		renew_at: start + (end - start) * 2 / 3,
		can_replace: false,
		ari_window: None,
		ari_check: None,
	})
}
fn private_key() -> Result<String> {
	Ok(String::from_utf8(
		PKey::from_rsa(Rsa::generate(3072)?)?.private_key_to_pem_pkcs8()?,
	)?)
}
fn csr(domain: &str, key: &str) -> Result<Vec<u8>> {
	let key = PKey::private_key_from_pem(key.as_bytes())?;
	let mut name = X509NameBuilder::new()?;
	name.append_entry_by_text("CN", domain)?;
	let mut request = X509Req::builder()?;
	request.set_subject_name(&name.build())?;
	request.set_pubkey(&key)?;
	let mut extensions = Stack::new()?;
	extensions.push(
		SubjectAlternativeName::new()
			.dns(domain)
			.build(&request.x509v3_context(None))?,
	)?;
	request.add_extensions(&extensions)?;
	request.sign(&key, MessageDigest::sha256())?;
	Ok(request.build().to_der()?)
}
async fn renewal(account: &Account, cert: &mut Certificate) {
	if cert.ari_check.is_some_and(|next| next > Utc::now()) {
		return;
	}
	cert.ari_check = Some(Utc::now() + chrono::Duration::hours(12));
	let result = async {
		let leaf = X509::from_pem(cert.chain.as_bytes())?;
		let der = rustls_pki_types::CertificateDer::from(leaf.to_der()?);
		let id = CertificateIdentifier::try_from(&der).map_err(anyhow::Error::msg)?;
		let (info, retry) = account.renewal_info(&id).await?;
		let start = info.suggested_window.start.unix_timestamp();
		let end = info.suggested_window.end.unix_timestamp();
		ensure!(
			end > start && end <= date(leaf.not_after())?.timestamp(),
			"ACME yenileme aralığı geçersiz."
		);
		if cert.ari_window != Some((start, end)) {
			let when = rand::thread_rng().gen_range(start..end);
			cert.renew_at =
				DateTime::from_timestamp(when, 0).context("ACME yenileme zamanı geçersiz.")?;
			cert.ari_window = Some((start, end));
		}
		cert.ari_check =
			Some(Utc::now() + chrono::Duration::seconds(retry.as_secs().clamp(3600, 86400) as i64));
		Ok::<_, anyhow::Error>(())
	}
	.await;
	if result.is_err() {
		tracing::debug!("ACME ARI alınamadı; sertifika ömrüne göre yenileme kullanılacak.");
	}
}
pub(crate) async fn ensure_certificate<P: Persistence>(
	state: &mut State,
	persistence: &P,
	transport: Transport,
	directory: &str,
	domain: &str,
	email: &str,
	spec: &str,
) -> Result<Certificate> {
	if state.spec != spec {
		state.spec = spec.into();
		state.pending = None;
		state.certificate = None;
		persistence.save(state).await?;
	}
	// A migrated Certbot certificate needs no new account until renewal is due.
	if !state.accounts.contains_key(directory)
		&& let Some(cert) = &state.certificate
		&& cert.renew_at > Utc::now()
	{
		return Ok(cert.clone());
	}
	let account = if let Some(saved) = state.accounts.get(directory) {
		let credentials = serde_json::from_value(saved.credentials.clone())
			.map_err(|_| anyhow::anyhow!("ACME hesap kaydı okunamadı."))?;
		Account::builder_with_http(Box::new(transport))
			.from_credentials(credentials)
			.await?
	} else {
		let (account, credentials) = Account::builder_with_http(Box::new(transport))
			.create(
				&NewAccount {
					contact: &[&format!("mailto:{email}")],
					terms_of_service_agreed: true,
					only_return_existing: false,
				},
				directory.into(),
				None,
			)
			.await?;
		// A certificate from a previous account cannot use ARI replacement.
		if let Some(cert) = &mut state.certificate {
			cert.can_replace = false;
		}
		state.accounts.insert(
			directory.into(),
			AccountState {
				email: email.into(),
				credentials: serde_json::to_value(credentials)?,
			},
		);
		persistence.save(state).await?;
		account
	};
	if state.accounts[directory].email != email {
		account
			.update_contacts(&[&format!("mailto:{email}")])
			.await?;
		state.accounts.get_mut(directory).unwrap().email = email.into();
		persistence.save(state).await?;
	}
	if let Some(cert) = &mut state.certificate {
		renewal(&account, cert).await;
		if cert.renew_at > Utc::now() {
			let output = cert.clone();
			persistence.save(state).await?;
			return Ok(output);
		}
	}
	let mut order = if let Some(pending) = &state.pending {
		match account.order(pending.url.clone()).await {
			Ok(order) => order,
			Err(error) => {
				if matches!(&error, instant_acme::Error::Api(problem) if problem.status == Some(404))
				{
					state.pending = None;
					persistence.save(state).await?;
				}
				return Err(error.into());
			}
		}
	} else {
		let identifiers = [Identifier::Dns(domain.into())];
		let previous = state
			.certificate
			.as_ref()
			.filter(|cert| cert.can_replace)
			.and_then(|cert| {
				let der = rustls_pki_types::CertificateDer::from(
					X509::from_pem(cert.chain.as_bytes()).ok()?.to_der().ok()?,
				);
				CertificateIdentifier::try_from(&der)
					.ok()
					.map(CertificateIdentifier::into_owned)
			});
		let mut new = NewOrder::new(&identifiers);
		if let Some(previous) = previous {
			new = new.replaces(previous);
		}
		let order = account.new_order(&new).await?;
		state.pending = Some(Pending {
			url: order.url().into(),
			key: tokio::task::spawn_blocking(private_key).await??,
		});
		persistence.save(state).await?;
		order
	};
	if order.state().status == OrderStatus::Invalid {
		state.pending = None;
		persistence.save(state).await?;
		anyhow::bail!("ACME siparişi geçersiz; sonraki denemede yeniden oluşturulacak.");
	}
	if order.state().status == OrderStatus::Pending {
		let mut authorizations = order.authorizations();
		while let Some(result) = authorizations.next().await {
			let mut authorization = result?;
			if authorization.status == AuthorizationStatus::Valid {
				continue;
			}
			ensure!(
				authorization.status == AuthorizationStatus::Pending,
				"ACME alan adı doğrulaması başarısız."
			);
			let mut challenge = authorization
				.challenge(ChallengeType::Http01)
				.context("ACME HTTP-01 doğrulaması sunulmuyor.")?;
			persistence
				.present(&challenge.token, challenge.key_authorization().as_str())
				.await?;
			challenge.set_ready().await?;
		}
	}
	if matches!(order.state().status, OrderStatus::Pending) {
		order.poll_ready(&RetryPolicy::default()).await?;
	}
	let key = state
		.pending
		.as_ref()
		.context("ACME sipariş anahtarı eksik.")?
		.key
		.clone();
	if order.state().status == OrderStatus::Ready {
		order.finalize_csr(&csr(domain, &key)?).await?;
	}
	let chain = order.poll_certificate(&RetryPolicy::default()).await?;
	let mut certificate = cached(chain, key)?;
	certificate.can_replace = true;
	let leaf = X509::from_pem(certificate.chain.as_bytes())?;
	ensure!(
		date(leaf.not_after())? > Utc::now(),
		"ACME sertifikasının süresi dolmuş."
	);
	ensure!(
		leaf.subject_alt_names()
			.is_some_and(|names| names.iter().any(|name| name.dnsname() == Some(domain))),
		"Sertifika alan adı uyuşmuyor."
	);
	renewal(&account, &mut certificate).await;
	state.certificate = Some(certificate.clone());
	state.pending = None;
	persistence.save(state).await?;
	Ok(certificate)
}

#[cfg(test)]
#[path = "acme_client_tests.rs"]
mod tests;
