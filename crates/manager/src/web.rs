use crate::{
	auth::{self, User},
	i18n, management, readmodels as views,
	store::Store,
};
use axum::{
	Form, Router,
	extract::{DefaultBodyLimit, Path, Query, State},
	http::{HeaderMap, StatusCode, header},
	middleware::{self, Next},
	response::{
		IntoResponse, Redirect, Response, Sse,
		sse::{Event, KeepAlive},
	},
	routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx_core::{query::query, query_scalar::query_scalar, row::Row};
use std::{convert::Infallible, time::Duration};
use uuid::Uuid;

#[derive(Clone)]
pub struct WebState {
	pub store: Store,
	pub origin: String,
	pub dummy_hash: String,
}
impl WebState {
	pub fn new(store: Store, origin: String) -> anyhow::Result<Self> {
		let origin = origin.trim_end_matches('/').to_owned();
		anyhow::ensure!(origin.starts_with("https://"), "Panel adresi HTTPS olmalı.");
		Ok(Self {
			store,
			origin,
			dummy_hash: auth::hash_password(&auth::nonce())?,
		})
	}
}
pub fn router(state: WebState) -> Router {
	Router::new()
		.route("/f/{tenant}/{farm}/{seed}", get(published_farm_token))
		.route("/s/{tenant}/{server}", get(published_server_token))
		.nest("/api/manage", management_api())
		.layer(DefaultBodyLimit::max(512 * 1024))
		.layer(middleware::from_fn(security))
		.layer(middleware::from_fn(i18n::middleware))
		.with_state(state)
}
pub(crate) async fn security(request: axum::extract::Request, next: Next) -> Response {
	let mut response = next.run(request).await;
	for (name, value) in [
		("cache-control", "no-store"),
		("x-content-type-options", "nosniff"),
		("referrer-policy", "same-origin"),
		(
			"content-security-policy",
			"default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
		),
		(
			"permissions-policy",
			"camera=(), microphone=(), geolocation=()",
		),
	] {
		response.headers_mut().insert(
			axum::http::HeaderName::from_static(name),
			axum::http::HeaderValue::from_static(value),
		);
	}
	response
}
pub struct PanelError(pub StatusCode, pub &'static str);
impl IntoResponse for PanelError {
	fn into_response(self) -> Response {
		if self.0 == StatusCode::UNAUTHORIZED {
			return Redirect::to("/signin").into_response();
		}
		(self.0, views::error(self.1)).into_response()
	}
}
impl From<anyhow::Error> for PanelError {
	fn from(e: anyhow::Error) -> Self {
		tracing::error!(%e,"Panel işlemi başarısız");
		Self(
			StatusCode::SERVICE_UNAVAILABLE,
			"İşlem tamamlanamadı. Bilgileri kontrol edip yeniden deneyin.",
		)
	}
}
impl From<sqlx_core::error::Error> for PanelError {
	fn from(e: sqlx_core::error::Error) -> Self {
		anyhow::Error::from(e).into()
	}
}
fn secret_response(user: &User, title: &str, description: &str, value: &str) -> Response {
	if user.json {
		axum::Json(json!({"value":value})).into_response()
	} else {
		views::secret(user, title, description, value).into_response()
	}
}
fn bad(message: &'static str) -> PanelError {
	PanelError(StatusCode::BAD_REQUEST, message)
}
fn check_origin(state: &WebState, headers: &HeaderMap) -> Result<(), PanelError> {
	if headers.get("origin").and_then(|h| h.to_str().ok()) != Some(state.origin.as_str()) {
		return Err(PanelError(
			StatusCode::FORBIDDEN,
			"İsteğin kaynağı doğrulanamadı.",
		));
	}
	Ok(())
}
#[derive(Clone, Copy)]
enum Permission {
	Read,
	Tokens,
	Write,
	Admin,
}
async fn require(
	state: &WebState,
	headers: &HeaderMap,
	csrf: Option<&str>,
	permission: Permission,
) -> Result<User, PanelError> {
	let user = auth::user(&state.store, headers)
		.await?
		.ok_or(PanelError(StatusCode::UNAUTHORIZED, "Oturum gerekli."))?;
	if let Some(csrf) = csrf.filter(|_| !user.bot) {
		check_origin(state, headers)?;
		if !auth::same_token(csrf, &user.csrf) {
			return Err(PanelError(
				StatusCode::FORBIDDEN,
				"Form süresi doldu. Sayfayı yenileyin.",
			));
		}
	}
	if matches!(permission, Permission::Tokens) && !user.can_tokens()
		|| matches!(permission, Permission::Write) && !user.can_write()
		|| matches!(permission, Permission::Admin) && !user.is_admin()
	{
		return Err(PanelError(
			StatusCode::FORBIDDEN,
			"Bu işlem için yetkiniz yok.",
		));
	}
	Ok(user)
}
#[derive(Deserialize)]
struct LoginForm {
	#[serde(default)]
	code: String,
	email: String,
	password: String,
	#[serde(default)]
	csrf: String,
}
async fn login(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<LoginForm>,
) -> Result<Response, PanelError> {
	check_origin(&state, &headers)?;
	let cookie = auth::cookie(&headers, auth::LOGIN_COOKIE).ok_or(PanelError(
		StatusCode::FORBIDDEN,
		"Giriş formunu yenileyin.",
	))?;
	if !auth::same_token(&cookie, &form.csrf) {
		return Err(PanelError(
			StatusCode::FORBIDDEN,
			"Giriş formunu yenileyin.",
		));
	}
	let address = form.email.trim().to_ascii_lowercase();
	if address.len() > 254 || form.password.len() > 128 {
		return Err(bad("Giriş bilgileri geçersiz."));
	}
	let peer = headers
		.get("x-real-ip")
		.and_then(|v| v.to_str().ok())
		.filter(|v| v.parse::<std::net::IpAddr>().is_ok())
		.unwrap_or("local");
	let peer_key = Sha256::digest(format!("ip:{peer}").as_bytes()).to_vec();
	let peer_count:i32=query_scalar("INSERT INTO login_attempts(key,failures,window_start) VALUES($1,1,now()) ON CONFLICT(key) DO UPDATE SET failures=CASE WHEN login_attempts.window_start<now()-interval '10 minutes' THEN 1 ELSE login_attempts.failures+1 END,window_start=CASE WHEN login_attempts.window_start<now()-interval '10 minutes' THEN now() ELSE login_attempts.window_start END RETURNING failures").bind(peer_key).fetch_one(&state.store.pool).await?;
	if peer_count > 100 {
		return Err(PanelError(
			StatusCode::TOO_MANY_REQUESTS,
			"Çok sayıda giriş denemesi. 10 dakika sonra yeniden deneyin.",
		));
	}
	let attempt_key = Sha256::digest(format!("email:{address}").as_bytes()).to_vec();
	query("DELETE FROM login_attempts WHERE window_start<now()-interval '1 day'")
		.execute(&state.store.pool)
		.await?;
	let count:i32=query_scalar("INSERT INTO login_attempts(key,failures,window_start) VALUES($1,1,now()) ON CONFLICT(key) DO UPDATE SET failures=CASE WHEN login_attempts.window_start<now()-interval '10 minutes' THEN 1 ELSE login_attempts.failures+1 END,window_start=CASE WHEN login_attempts.window_start<now()-interval '10 minutes' THEN now() ELSE login_attempts.window_start END RETURNING failures")
		.bind(&attempt_key).fetch_one(&state.store.pool).await?;
	if count > 20 {
		return Err(PanelError(
			StatusCode::TOO_MANY_REQUESTS,
			"Çok sayıda giriş denemesi. 10 dakika sonra yeniden deneyin.",
		));
	}
	let account = query(
		"SELECT id,default_tenant_id,password_hash,active,auth_version FROM accounts WHERE email=$1",
	)
	.bind(&address)
	.fetch_optional(&state.store.pool)
	.await?;
	let hash = account
		.as_ref()
		.map(|a| a.get::<String, _>("password_hash"))
		.unwrap_or(state.dummy_hash.clone());
	let verified = auth::verify_password(form.password, hash).await;
	if !verified || !account.as_ref().is_some_and(|a| a.get::<bool, _>("active")) {
		return Ok((
			StatusCode::UNAUTHORIZED,
			axum::Json(json!({"error":"E-posta veya parola hatalı."})),
		)
			.into_response());
	}
	let account = account.ok_or(bad("Giriş bilgileri geçersiz."))?;
	let id: Uuid = account.get("id");
	let tenant: Uuid = account.get("default_tenant_id");
	let mut tx = state.store.begin(tenant).await?;
	if !account_security::verify_second(&state, &mut tx, id, &form.code).await? {
		if form.code.is_empty() {
			return Ok(axum::Json(json!({"mfa_required":true})).into_response());
		}
		return Err(bad("Doğrulama kodu veya kurtarma kodu geçersiz."));
	}
	tx.commit().await?;
	finish_login(&state, id, address, tenant, account.get("auth_version")).await
}
async fn finish_login(
	state: &WebState,
	id: Uuid,
	address: String,
	tenant: Uuid,
	version: Uuid,
) -> Result<Response, PanelError> {
	let token = auth::nonce();
	let csrf = auth::nonce();
	let mut tx = state.store.begin(tenant).await?;
	query("SELECT id FROM accounts WHERE id=$1 AND active AND auth_version=$2 FOR SHARE")
		.bind(id)
		.bind(version)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(bad("Giriş bilgileri değişti. Yeniden giriş yapın."))?;
	let role: String =
		query_scalar("SELECT role FROM memberships WHERE tenant_id=$1 AND account_id=$2")
			.bind(tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(bad("Çalışma alanı üyeliği bulunamadı."))?;
	query("DELETE FROM web_sessions WHERE expires_at<=now()")
		.execute(&mut *tx)
		.await?;
	query("INSERT INTO web_sessions(token_hash,tenant_id,account_id,csrf,expires_at) VALUES($1,$2,$3,$4,now()+interval '8 hours')")
		.bind(Sha256::digest(token.as_bytes()).to_vec()).bind(tenant).bind(id).bind(&csrf).execute(&mut *tx).await?;
	query("DELETE FROM login_attempts WHERE key=$1")
		.bind(Sha256::digest(format!("email:{address}").as_bytes()).to_vec())
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&User {
			id,
			tenant,
			email: address,
			tenant_name: String::new(),
			role,
			csrf,
			bot: false,
			json: false,
		},
		"Oturum açıldı",
		"panel",
	)
	.await?;
	tx.commit().await?;
	let mut response = Redirect::to("/").into_response();
	response.headers_mut().append(
		header::SET_COOKIE,
		auth::cookie_header(auth::COOKIE, &token, 28800)
			.parse()
			.map_err(|_| bad("Oturum oluşturulamadı."))?,
	);
	response.headers_mut().append(
		header::SET_COOKIE,
		auth::cookie_header(auth::LOGIN_COOKIE, "", 0)
			.parse()
			.map_err(|_| bad("Oturum oluşturulamadı."))?,
	);
	Ok(response)
}
#[derive(Deserialize)]
struct CsrfForm {
	#[serde(default)]
	csrf: String,
}
async fn logout(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<CsrfForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Read).await?;
	let token = auth::cookie(&headers, auth::COOKIE).ok_or(bad("Oturum gerekli."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	query("DELETE FROM web_sessions WHERE token_hash=$1")
		.bind(Sha256::digest(token.as_bytes()).to_vec())
		.execute(&mut *tx)
		.await?;
	auth::audit(&mut tx, &user, "Oturum kapatıldı", "panel").await?;
	tx.commit().await?;
	Ok((
		[(header::SET_COOKIE, auth::cookie_header(auth::COOKIE, "", 0))],
		Redirect::to("/signin"),
	)
		.into_response())
}
#[derive(Default, Deserialize)]
pub struct Filter {
	#[serde(default)]
	pub q: String,
	#[serde(default)]
	pub notice: String,
	#[serde(default = "first_page")]
	pub p: usize,
}
fn first_page() -> usize {
	1
}
async fn dashboard(
	State(state): State<WebState>,
	headers: HeaderMap,
	Query(filter): Query<Filter>,
) -> Result<Response, PanelError> {
	render(&state, &headers, "overview", filter).await
}
async fn page(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(page): Path<String>,
	Query(filter): Query<Filter>,
) -> Result<Response, PanelError> {
	if !["servers", "tokens", "sessions", "users", "audit", "account"].contains(&page.as_str()) {
		return Err(PanelError(StatusCode::NOT_FOUND, "Sayfa bulunamadı."));
	}
	render(&state, &headers, &page, filter).await
}
async fn render(
	state: &WebState,
	headers: &HeaderMap,
	page: &str,
	filter: Filter,
) -> Result<Response, PanelError> {
	let user = require(state, headers, None, Permission::Read).await?;
	if page == "users" && !user.is_admin() {
		return Err(PanelError(
			StatusCode::FORBIDDEN,
			"Kullanıcı yönetimi için yönetici rolü gerekli.",
		));
	}
	if filter.q.len() > 120 || filter.p == 0 || filter.p > 1_000_000 {
		return Err(bad("Arama veya sayfa numarası geçersiz."));
	}
	let data = views::load(&state.store, &user, &filter.q, filter.p, page).await?;
	Ok(if user.json {
		axum::Json(serde_json::to_value(data).map_err(anyhow::Error::from)?).into_response()
	} else {
		views::panel(page, &user, data, &filter.notice).into_response()
	})
}
#[derive(Deserialize)]
struct FarmForm {
	#[serde(default)]
	csrf: String,
	name: String,
}
async fn add_farm(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<FarmForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	let name =
		management::valid_name(&form.name).map_err(|_| bad("Grup adı 1–120 bayt olmalı."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	let id = Uuid::new_v4();
	query("INSERT INTO farms(tenant_id,id,name) VALUES($1,$2,$3)")
		.bind(user.tenant)
		.bind(id)
		.bind(name)
		.execute(&mut *tx)
		.await?;
	auth::audit(&mut tx, &user, "Sunucu grubu oluşturuldu", &id.to_string()).await?;
	tx.commit().await?;
	Ok(Redirect::to("/servers?notice=saved").into_response())
}
#[derive(Deserialize)]
struct ServerForm {
	#[serde(default)]
	csrf: String,
	name: String,
	host: String,
	port: u16,
	#[serde(default)]
	farm: String,
}
fn optional_uuid(value: &str) -> Result<Option<Uuid>, PanelError> {
	if value.is_empty() {
		Ok(None)
	} else {
		Uuid::parse_str(value)
			.map(Some)
			.map_err(|_| bad("Grup seçimi geçersiz."))
	}
}
async fn add_server(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<ServerForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	let name = management::valid_name(&form.name).map_err(|_| bad("Sunucu adı geçersiz."))?;
	let farm = optional_uuid(&form.farm)?;
	let config =
		tokio::task::spawn_blocking(move || management::make_config(&form.host, form.port))
			.await
			.map_err(|_| bad("Sertifika oluşturulamadı."))?
			.map_err(|_| bad("DNS/IP veya port geçersiz."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	if let Some(farm) = farm {
		let owned: bool =
			query_scalar("SELECT EXISTS(SELECT FROM farms WHERE tenant_id=$1 AND id=$2)")
				.bind(user.tenant)
				.bind(farm)
				.fetch_one(&mut *tx)
				.await?;
		if !owned {
			return Err(PanelError(
				StatusCode::NOT_FOUND,
				"Sunucu grubu bulunamadı.",
			));
		}
	}
	let (id, credential) = management::register(
		&mut tx,
		&state.store.vault,
		user.tenant,
		&name,
		farm,
		config,
	)
	.await?;
	auth::audit(&mut tx, &user, "Sunucu kaydedildi", &id.to_string()).await?;
	tx.commit().await?;
	let settings =
		serde_json::to_string_pretty(&crate::install::settings(&state.origin, &credential))
			.map_err(anyhow::Error::from)?;
	Ok(if user.json {
		axum::Json(json!({"id":id,"settings":serde_json::from_str::<serde_json::Value>(&settings).map_err(anyhow::Error::from)?,"commands":crate::install::commands(&serde_json::from_str::<serde_json::Value>(&settings).map_err(anyhow::Error::from)?)})).into_response()
	} else {
		views::installation(&user, id, &settings).into_response()
	})
}
fn rotation_confirmation(hash: &[u8], csrf: &str) -> String {
	let mut digest = Sha256::new();
	digest.update(b"vhm-confirm-rotation-v1:");
	digest.update(hash);
	digest.update(csrf.as_bytes());
	URL_SAFE_NO_PAD.encode(digest.finalize())
}
#[derive(Deserialize)]
struct RemoveServerForm {
	#[serde(default)]
	csrf: String,
	name: String,
	#[serde(default)]
	confirmed: bool,
}
async fn server_removal(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Admin).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let name: String = query_scalar("SELECT name FROM servers WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	Ok(axum::Json(json!({"id":id,"name":name})).into_response())
}
async fn remove_server(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<RemoveServerForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	if !form.confirmed {
		return Err(bad("Sunucuyu silmek için etkilerini okuyup onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	crate::server_profiles::lock(&mut tx, user.tenant).await?;
	// ACME callbacks lock the order before the server; keep the same lock order.
	let orders = query("SELECT lease_until>now() AS busy FROM acme_orders WHERE tenant_id=$1 AND server_id=$2 FOR UPDATE")
		.bind(user.tenant).bind(id).fetch_all(&mut *tx).await?;
	let name: String =
		query_scalar("SELECT name FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	if form.name != name {
		return Err(bad("Onay için sunucu adını tam olarak yazın."));
	}
	let installing: bool = query_scalar("SELECT EXISTS(SELECT FROM install_jobs WHERE tenant_id=$1 AND server_id=$2 AND status IN ('Queued','Running'))")
		.bind(user.tenant).bind(id).fetch_one(&mut *tx).await?;
	if installing
		|| orders
			.iter()
			.any(|row| row.get::<Option<bool>, _>("busy") == Some(true))
	{
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Devam eden kurulum veya sertifika işlemi tamamlanmadan sunucu silinemez.",
		));
	}
	let published: bool = query_scalar(
		"SELECT EXISTS(SELECT FROM external_publications WHERE tenant_id=$1 AND seed_id=$2)",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_one(&mut *tx)
	.await?;
	if published {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Bu sunucu grup adresi yayımında kullanılıyor. Önce Sunucu grupları → Harici yayım bölümünden ilgili yayım hedefini kaldırın.",
		));
	}
	for statement in [
		"DELETE FROM ad_rewards WHERE tenant_id=$1 AND session_id IN (SELECT id FROM sessions WHERE tenant_id=$1 AND (server_id=$2 OR token_id IN (SELECT id FROM access_tokens WHERE tenant_id=$1 AND server_id=$2)))",
		"DELETE FROM sessions WHERE tenant_id=$1 AND (server_id=$2 OR token_id IN (SELECT id FROM access_tokens WHERE tenant_id=$1 AND server_id=$2))",
		"DELETE FROM access_devices WHERE tenant_id=$1 AND token_id IN (SELECT id FROM access_tokens WHERE tenant_id=$1 AND server_id=$2)",
		"DELETE FROM access_codes WHERE tenant_id=$1 AND token_id IN (SELECT id FROM access_tokens WHERE tenant_id=$1 AND server_id=$2)",
		"DELETE FROM access_tokens WHERE tenant_id=$1 AND server_id=$2",
		"DELETE FROM acme_challenges WHERE tenant_id=$1 AND server_id=$2",
		"DELETE FROM acme_orders WHERE tenant_id=$1 AND server_id=$2",
		"DELETE FROM server_samples WHERE tenant_id=$1 AND server_id=$2",
		"DELETE FROM install_jobs WHERE tenant_id=$1 AND server_id=$2",
		"DELETE FROM servers WHERE tenant_id=$1 AND id=$2",
	] {
		query(statement)
			.bind(user.tenant)
			.bind(id)
			.execute(&mut *tx)
			.await?;
	}
	query("DELETE FROM notification_states WHERE tenant_id=$1 AND resource IN ('server/'||$2,'autosign/'||$2)")
		.bind(user.tenant).bind(id.to_string()).execute(&mut *tx).await?;
	auth::audit(&mut tx, &user, "Sunucu silindi", &id.to_string()).await?;
	tx.commit().await?;
	Ok(Redirect::to("/servers").into_response())
}
async fn confirm_credential(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Write).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query("SELECT name,credential_hash FROM servers WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let proof = rotation_confirmation(&row.get::<Vec<u8>, _>("credential_hash"), &user.csrf);
	Ok(if user.json {
		axum::Json(json!({"confirmation":proof})).into_response()
	} else {
		views::confirm_credential(&user, id, &row.get::<String, _>("name"), &proof).into_response()
	})
}
#[derive(Deserialize)]
struct RotateCredentialForm {
	#[serde(default)]
	csrf: String,
	#[serde(default)]
	confirmed: bool,
	#[serde(default)]
	confirmation: String,
}
async fn rotate_credential(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<RotateCredentialForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad(
			"Kimliği yenilemek için etkilerini okuyup onay kutusunu işaretleyin.",
		));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let hash: Vec<u8> =
		query_scalar("SELECT credential_hash FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	if !auth::same_token(
		&form.confirmation,
		&rotation_confirmation(&hash, &user.csrf),
	) {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Onay formu artık geçerli değil. Sunucu sayfasından yeniden açın.",
		));
	}
	let credential = format!("{}.{id}.{}", user.tenant, auth::nonce());
	query("UPDATE servers SET credential_hash=$3,agent_credential=$4 WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(Sha256::digest(credential.as_bytes()).to_vec())
		.bind(state.store.vault.seal(
			credential.as_bytes(),
			&format!("{}:{id}:agent", user.tenant),
		)?)
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Sunucu bağlantı kimliği yenilendi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	let settings =
		serde_json::to_string_pretty(&crate::install::settings(&state.origin, &credential))
			.map_err(anyhow::Error::from)?;
	if user.json {
		let settings: serde_json::Value =
			serde_json::from_str(&settings).map_err(anyhow::Error::from)?;
		return Ok(axum::Json(
			json!({"id":id,"commands":crate::install::commands(&settings),"settings":settings}),
		)
		.into_response());
	}
	Ok(secret_response(
		&user,
		"Yeni sunucu bağlantı ayarı",
		"Önceki kimlik geçersizleştirildi. Aşağıdaki ayarı sunucunuza uygulayın.",
		&settings,
	)
	.into_response())
}

#[derive(Deserialize)]
struct EditServerForm {
	#[serde(default)]
	csrf: String,
	name: String,
	host: Option<String>,
	port: Option<u16>,
	#[serde(default)]
	farm: String,
	#[serde(default)]
	paused: bool,
}
async fn edit_server(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<EditServerForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	let name = management::valid_name(&form.name).map_err(|_| bad("Sunucu adı geçersiz."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	crate::server_profiles::lock(&mut tx, user.tenant).await?;
	let destination = optional_uuid(&form.farm)?;
	let inherited = crate::server_profiles::assigned(&mut tx, user.tenant, destination).await?;
	if let Some(farm) = destination {
		let owned: bool =
			query_scalar("SELECT EXISTS(SELECT FROM farms WHERE tenant_id=$1 AND id=$2)")
				.bind(user.tenant)
				.bind(farm)
				.fetch_one(&mut *tx)
				.await?;
		if !owned {
			return Err(PanelError(
				StatusCode::NOT_FOUND,
				"Sunucu grubu bulunamadı.",
			));
		}
	}
	let shared =
		crate::farms::load_certificates(&mut tx, &state.store.vault, user.tenant, destination)
			.await?;
	let row = query(
		"SELECT configuration,farm_id,management FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let encrypted: Vec<u8> = row.get("configuration");
	let old_farm: Option<Uuid> = row.get("farm_id");
	let context = format!("{}:{id}:config", user.tenant);
	let mut config: serde_json::Value =
		serde_json::from_slice(&state.store.vault.open(&encrypted, &context)?)
			.map_err(anyhow::Error::from)?;
	let (old_host, old_port) = management::endpoint(&config)?;
	let mut endpoint_changed = management::update_endpoint(
		&mut config,
		form.host.as_deref().unwrap_or(&old_host),
		form.port.unwrap_or(old_port),
	)
	.map_err(|_| bad("DNS/IP veya port geçersiz."))?;
	let mut inherited_policy = None;
	if old_farm != destination
		&& let Some(profile) = inherited
	{
		crate::server_profiles::replace(&mut config, &profile)?;
		inherited_policy = Some(profile.management);
		endpoint_changed = true;
	}
	if old_farm != destination
		&& let Some(shared) = shared
	{
		crate::farms::apply_certificates(&mut config, &shared)
			.map_err(|_| bad("Grup sertifikası uygulanamadı."))?;
		endpoint_changed = true;
	}
	if let Some(policy) = inherited_policy {
		crate::server_profiles::save(
			&state.store.vault,
			&mut tx,
			user.tenant,
			id,
			&mut config,
			&policy,
		)
		.await?;
	} else if endpoint_changed {
		let code = Uuid::new_v4().to_string();
		config["configCode"] = code.clone().into();
		let sealed = state.store.vault.seal(
			&serde_json::to_vec(&config).map_err(anyhow::Error::from)?,
			&context,
		)?;
		query("UPDATE servers SET configuration=$3,config_code=$4 WHERE tenant_id=$1 AND id=$2")
			.bind(user.tenant)
			.bind(id)
			.bind(sealed)
			.bind(code)
			.execute(&mut *tx)
			.await?;
	}
	if let Some(farm) = optional_uuid(&form.farm)? {
		let owned: bool =
			query_scalar("SELECT EXISTS(SELECT FROM farms WHERE tenant_id=$1 AND id=$2)")
				.bind(user.tenant)
				.bind(farm)
				.fetch_one(&mut *tx)
				.await?;
		if !owned {
			return Err(PanelError(
				StatusCode::NOT_FOUND,
				"Sunucu grubu bulunamadı.",
			));
		}
	}
	let affected =
		query("UPDATE servers SET name=$3,farm_id=$4,paused=$5 WHERE tenant_id=$1 AND id=$2")
			.bind(user.tenant)
			.bind(id)
			.bind(name)
			.bind(optional_uuid(&form.farm)?)
			.bind(form.paused)
			.execute(&mut *tx)
			.await?
			.rows_affected();
	if affected != 1 {
		return Err(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."));
	}
	auth::audit(&mut tx, &user, "Sunucu güncellendi", &id.to_string()).await?;
	tx.commit().await?;
	Ok(Redirect::to("/servers?notice=saved").into_response())
}
async fn server_configuration(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query(
		"SELECT name,configuration,config_code,status FROM servers WHERE tenant_id=$1 AND id=$2",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let config: serde_json::Value = serde_json::from_slice(&state.store.vault.open(
		&row.get::<Vec<u8>, _>("configuration"),
		&format!("{}:{id}:config", user.tenant),
	)?)
	.map_err(anyhow::Error::from)?;
	if user.json {
		return Ok(axum::Json(json!({"id":id,"name":row.get::<String,_>("name"),"base_code":row.get::<String,_>("config_code"),"settings":vpnhood_protocol::config::editable(&config),"status":row.get::<Option<serde_json::Value>,_>("status")})).into_response());
	}
	Ok(views::configuration(
		&user,
		id,
		&row.get::<String, _>("name"),
		&row.get::<String, _>("config_code"),
		vpnhood_protocol::config::editable(&config),
		row.get("status"),
		None,
	)
	.into_response())
}
#[derive(Deserialize)]
struct ConfigurationForm {
	#[serde(default)]
	csrf: String,
	base_code: String,
	#[serde(deserialize_with = "json_text")]
	settings: String,
	#[serde(default)]
	confirmed: bool,
}
async fn save_configuration(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<ConfigurationForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("Yapılandırma değişikliğinin etkilerini onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query("SELECT name,configuration,config_code,status FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
		.bind(user.tenant).bind(id).fetch_optional(&mut *tx).await?
		.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let current_code: String = row.get("config_code");
	if current_code != form.base_code {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Ayarlar başka bir işlemle değişmiş. Sayfayı yenileyin.",
		));
	}
	let context = format!("{}:{id}:config", user.tenant);
	let mut config: serde_json::Value = serde_json::from_slice(
		&state
			.store
			.vault
			.open(&row.get::<Vec<u8>, _>("configuration"), &context)?,
	)
	.map_err(anyhow::Error::from)?;
	let settings = serde_json::from_str::<serde_json::Value>(&form.settings);
	let validation = settings
		.as_ref()
		.map_err(|e| e.to_string())
		.and_then(vpnhood_protocol::config::validate);
	if let Err(error) = validation {
		if user.json {
			return Ok(
				(StatusCode::BAD_REQUEST, axum::Json(json!({"error":error}))).into_response(),
			);
		}
		let submitted = settings.unwrap_or_else(|_| json!({}));
		return Ok((
			StatusCode::BAD_REQUEST,
			views::configuration(
				&user,
				id,
				&row.get::<String, _>("name"),
				&current_code,
				submitted,
				row.get("status"),
				Some(error),
			),
		)
			.into_response());
	}
	let settings = settings.expect("validated JSON");
	if vpnhood_protocol::config::editable(&config) != settings {
		vpnhood_protocol::config::replace(&mut config, settings)
			.map_err(|_| bad("Yapılandırma geçersiz."))?;
		let code = Uuid::new_v4().to_string();
		config["configCode"] = code.clone().into();
		let sealed = state.store.vault.seal(
			&serde_json::to_vec(&config).map_err(anyhow::Error::from)?,
			&context,
		)?;
		query("UPDATE servers SET configuration=$3,config_code=$4 WHERE tenant_id=$1 AND id=$2")
			.bind(user.tenant)
			.bind(id)
			.bind(sealed)
			.bind(code)
			.execute(&mut *tx)
			.await?;
		auth::audit(
			&mut tx,
			&user,
			"Sunucu yapılandırması değiştirildi",
			&id.to_string(),
		)
		.await?;
	}
	tx.commit().await?;
	Ok(Redirect::to(&format!("/servers/{id}/configuration")).into_response())
}

#[derive(Deserialize)]
struct TokenForm {
	#[serde(default)]
	csrf: String,
	#[serde(default)]
	profile: String,
	server: Uuid,
	name: String,
	count: usize,
	max_clients: i32,
	max_gib: u64,
	#[serde(default)]
	expires: String,
}
async fn add_tokens(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<TokenForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Tokens).await?;
	let name = management::valid_name(&form.name).map_err(|_| bad("Anahtar adı geçersiz."))?;
	if !(1..=100).contains(&form.count)
		|| !(0..=10000).contains(&form.max_clients)
		|| form.max_gib > 1_000_000
	{
		return Err(bad("Adet veya kota geçersiz."));
	}
	let expires = if form.expires.is_empty() {
		None
	} else {
		Some(
			DateTime::parse_from_rfc3339(&form.expires)
				.map_err(|_| {
					bad("Süre RFC3339 biçiminde olmalı; örnek: 2026-12-31T23:59:00+03:00.")
				})?
				.with_timezone(&Utc),
		)
	};
	if expires.is_some_and(|e| e <= Utc::now()) {
		return Err(bad("Son kullanma zamanı gelecekte olmalı."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let owned: bool =
		query_scalar("SELECT EXISTS(SELECT FROM servers WHERE tenant_id=$1 AND id=$2)")
			.bind(user.tenant)
			.bind(form.server)
			.fetch_one(&mut *tx)
			.await?;
	if !owned {
		return Err(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."));
	}
	let profile = if let Some(id) = optional_uuid(&form.profile)? {
		let value: serde_json::Value =
			query_scalar("SELECT policy FROM access_profiles WHERE tenant_id=$1 AND id=$2")
				.bind(user.tenant)
				.bind(id)
				.fetch_optional(&mut *tx)
				.await?
				.ok_or(PanelError(StatusCode::NOT_FOUND, "Profil bulunamadı."))?;
		Some((
			id,
			serde_json::from_value(value).map_err(anyhow::Error::from)?,
		))
	} else {
		None
	};
	let keys = management::create_tokens(
		&mut tx,
		&state.store.vault,
		user.tenant,
		form.server,
		&name,
		form.count,
		form.max_clients,
		(form.max_gib * 1024 * 1024 * 1024) as i64,
		expires,
		profile,
	)
	.await?;
	auth::audit(
		&mut tx,
		&user,
		"Erişim anahtarları oluşturuldu",
		&format!("{} adet / {}", keys.len(), form.server),
	)
	.await?;
	tx.commit().await?;
	if user.json {
		return Ok(axum::Json(json!({"keys":keys.into_iter().map(|(id,name,key)|json!({"id":id,"name":name,"key":key})).collect::<Vec<_>>()})).into_response());
	}
	let text = keys
		.into_iter()
		.map(|(_, name, key)| format!("{name}\n{key}"))
		.collect::<Vec<_>>()
		.join("\n\n");
	Ok(secret_response(
		&user,
		"Erişim anahtarları hazır",
		"Anahtarları güvenli biçimde saklayıp kullanıcılarınızla paylaşın. Bu sayfa önbelleğe alınmaz.",
		&text,
	)
	.into_response())
}
#[derive(Deserialize)]
struct BulkForm {
	#[serde(default)]
	confirmed: bool,
	#[serde(default)]
	csrf: String,
	ids: String,
	action: String,
	#[serde(default)]
	max_gib: u64,
	#[serde(default)]
	max_clients: i32,
	#[serde(default)]
	expires: String,
}
async fn bulk_tokens(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<BulkForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Tokens).await?;
	let ids: Vec<Uuid> = form
		.ids
		.split_whitespace()
		.map(Uuid::parse_str)
		.collect::<Result<_, _>>()
		.map_err(|_| bad("Anahtar seçimi geçersiz."))?;
	if ids.is_empty() || ids.len() > 100 {
		return Err(bad("1–100 anahtar seçin."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let owned = query(
		"SELECT id FROM access_tokens WHERE tenant_id=$1 AND id=ANY($2) ORDER BY id FOR UPDATE",
	)
	.bind(user.tenant)
	.bind(&ids)
	.fetch_all(&mut *tx)
	.await?;
	if owned.len() != ids.len() {
		return Err(PanelError(
			StatusCode::NOT_FOUND,
			"Seçilen anahtarlardan biri bulunamadı.",
		));
	}
	match form.action.as_str() {
		"delete" => {
			if !form.confirmed {
				return Err(bad("Kalıcı silme işlemini onaylayın."));
			}
			removal::delete_tokens(&mut tx, user.tenant, &ids).await?;
			query("DELETE FROM access_tokens WHERE tenant_id=$1 AND id=ANY($2)")
				.bind(user.tenant)
				.bind(&ids)
				.execute(&mut *tx)
				.await?;
		}
		"revoke" | "enable" => {
			query("UPDATE access_tokens SET revoked=$3 WHERE tenant_id=$1 AND id=ANY($2)")
				.bind(user.tenant)
				.bind(&ids)
				.bind(form.action == "revoke")
				.execute(&mut *tx)
				.await?;
		}
		"quota" => {
			if form.max_gib > 1_000_000 || !(0..=10000).contains(&form.max_clients) {
				return Err(bad("Kota geçersiz."));
			}
			query(
				"UPDATE access_tokens SET max_traffic=$3,max_clients=$4 WHERE tenant_id=$1 AND id=ANY($2)",
			)
			.bind(user.tenant)
			.bind(&ids)
			.bind((form.max_gib * 1024 * 1024 * 1024) as i64)
			.bind(form.max_clients)
			.execute(&mut *tx)
			.await?;
		}
		"expiry" => {
			let expires = if form.expires.is_empty() {
				None
			} else {
				Some(
					DateTime::parse_from_rfc3339(&form.expires)
						.map_err(|_| bad("Son kullanma zamanı RFC3339 biçiminde olmalı."))?
						.with_timezone(&Utc),
				)
			};
			if expires.is_some_and(|e| e <= Utc::now()) {
				return Err(bad("Son kullanma zamanı gelecekte olmalı."));
			}
			query("UPDATE access_tokens SET expires_at=$3 WHERE tenant_id=$1 AND id=ANY($2)")
				.bind(user.tenant)
				.bind(&ids)
				.bind(expires)
				.execute(&mut *tx)
				.await?;
		}
		_ => return Err(bad("Toplu işlem geçersiz.")),
	}
	query(
		"UPDATE sessions SET pending_notify=true WHERE tenant_id=$1 AND token_id=ANY($2) AND NOT closed",
	)
	.bind(user.tenant)
	.bind(&ids)
	.execute(&mut *tx)
	.await?;
	auth::audit(
		&mut tx,
		&user,
		"Toplu anahtar işlemi",
		&format!("{} / {} adet", form.action, ids.len()),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/access-keys?notice=saved").into_response())
}
async fn close_session(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<i64>,
	Form(form): Form<CsrfForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Tokens).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let affected =
		query("UPDATE sessions SET closed=true,pending_notify=true WHERE tenant_id=$1 AND id=$2")
			.bind(user.tenant)
			.bind(id)
			.execute(&mut *tx)
			.await?
			.rows_affected();
	if affected != 1 {
		return Err(PanelError(StatusCode::NOT_FOUND, "Oturum bulunamadı."));
	}
	auth::audit(&mut tx, &user, "VPN oturumu sonlandırıldı", &id.to_string()).await?;
	tx.commit().await?;
	Ok(Redirect::to("/sessions?notice=saved").into_response())
}
#[derive(Deserialize)]
struct UserForm {
	#[serde(default)]
	csrf: String,
	email: String,
	password: String,
	role: String,
}
async fn add_user(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<UserForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	if !["owner", "admin", "operator", "token_writer", "viewer"].contains(&form.role.as_str()) {
		return Err(bad("Rol geçersiz."));
	}
	if form.role == "owner" && !user.is_owner() {
		return Err(PanelError(
			StatusCode::FORBIDDEN,
			"Sahip rolünü yalnız sahip atayabilir.",
		));
	}
	let address = auth::email(&form.email).map_err(|_| bad("E-posta adresi geçersiz."))?;
	let hash = tokio::task::spawn_blocking(move || auth::hash_password(&form.password))
		.await
		.map_err(|_| bad("Parola işlenemedi."))?
		.map_err(|_| bad("Parola 16–128 bayt olmalı."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	let id = Uuid::new_v4();
	auth::insert_account(&mut tx, user.tenant, id, &address, &hash, &form.role).await?;
	auth::audit(&mut tx, &user, "Panel kullanıcısı eklendi", &address).await?;
	tx.commit().await?;
	Ok(Redirect::to("/users?notice=saved").into_response())
}
#[derive(Deserialize)]
struct EditUserForm {
	#[serde(default)]
	csrf: String,
	role: String,
	#[serde(default)]
	active: bool,
}
async fn edit_user(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<EditUserForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	if !["owner", "admin", "operator", "token_writer", "viewer"].contains(&form.role.as_str()) {
		return Err(bad("Rol geçersiz."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	query("SELECT id FROM tenants WHERE id=$1 FOR UPDATE")
		.bind(user.tenant)
		.fetch_one(&mut *tx)
		.await?;
	let target=query("SELECT m.role,a.active FROM memberships m JOIN accounts a ON a.id=m.account_id WHERE m.tenant_id=$1 AND m.account_id=$2").bind(user.tenant).bind(id).fetch_optional(&mut *tx).await?.ok_or(PanelError(StatusCode::NOT_FOUND,"Kullanıcı bulunamadı."))?;
	let is_bot: bool = query_scalar("SELECT EXISTS(SELECT FROM bots WHERE tenant_id=$1 AND id=$2)")
		.bind(user.tenant)
		.bind(id)
		.fetch_one(&mut *tx)
		.await?;
	if is_bot {
		return Err(bad("Bot rolünü değiştirmek için yeni bot oluşturun."));
	}
	let target_role: String = target.get("role");
	if (target_role == "owner" || form.role == "owner") && !user.is_owner() {
		return Err(PanelError(
			StatusCode::FORBIDDEN,
			"Sahip rolünü yalnız sahip değiştirebilir.",
		));
	}
	if target.get::<bool, _>("active")
		&& (!form.active || !["admin", "owner"].contains(&form.role.as_str()))
		&& ["admin", "owner"].contains(&target_role.as_str())
	{
		let admins:i64=query_scalar("SELECT count(*) FROM memberships m JOIN accounts a ON a.id=m.account_id WHERE m.tenant_id=$1 AND m.role IN ('admin','owner') AND a.active").bind(user.tenant).fetch_one(&mut *tx).await?;
		if admins <= 1 {
			return Err(bad(
				"Kiracının son etkin yöneticisi devre dışı bırakılamaz.",
			));
		}
	}
	if target_role == "owner"
		&& target.get::<bool, _>("active")
		&& (!form.active || form.role != "owner")
	{
		let owners:i64=query_scalar("SELECT count(*) FROM memberships m JOIN accounts a ON a.id=m.account_id WHERE m.tenant_id=$1 AND m.role='owner' AND a.active").bind(user.tenant).fetch_one(&mut *tx).await?;
		if owners <= 1 {
			return Err(bad("Kiracının son etkin sahibi devre dışı bırakılamaz."));
		}
	}
	query("UPDATE memberships SET role=$3 WHERE tenant_id=$1 AND account_id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(&form.role)
		.execute(&mut *tx)
		.await?;
	query("UPDATE accounts SET active=$2 WHERE id=$1")
		.bind(id)
		.bind(form.active)
		.execute(&mut *tx)
		.await?;
	if !form.active {
		query("DELETE FROM web_sessions WHERE account_id=$1")
			.bind(id)
			.execute(&mut *tx)
			.await?;
	}
	auth::audit(
		&mut tx,
		&user,
		"Kullanıcı rolü/durumu güncellendi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/users?notice=saved").into_response())
}
#[derive(Deserialize)]
struct PasswordForm {
	#[serde(default)]
	code: String,
	#[serde(default)]
	csrf: String,
	current_password: String,
	new_password: String,
}
async fn change_password(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<PasswordForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Read).await?;
	if user.bot {
		return Err(bad("Bu işlem insan hesabı oturumu gerektirir."));
	}
	account_security::rate(&state, &format!("security:{}", user.id), 20).await?;
	let account = query("SELECT password_hash,auth_version FROM accounts WHERE id=$1")
		.bind(user.id)
		.fetch_one(&state.store.pool)
		.await?;
	if !auth::verify_password(form.current_password, account.get("password_hash")).await {
		return Err(bad("Mevcut parola hatalı."));
	}
	let hash = tokio::task::spawn_blocking(move || auth::hash_password(&form.new_password))
		.await
		.map_err(|_| bad("Parola işlenemedi."))?
		.map_err(|_| bad("Parola 16–128 bayt olmalı."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	query("SELECT id FROM accounts WHERE id=$1 AND active AND auth_version=$2 FOR UPDATE")
		.bind(user.id)
		.bind(account.get::<Uuid, _>("auth_version"))
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(bad("Giriş bilgileri değişti. Yeniden giriş yapın."))?;
	if !account_security::verify_second(&state, &mut tx, user.id, &form.code).await? {
		return Err(bad("Doğrulama kodu veya kurtarma kodu geçersiz."));
	}
	query("DELETE FROM auth_challenges WHERE account_id=$1")
		.bind(user.id)
		.execute(&mut *tx)
		.await?;
	query("UPDATE accounts SET password_hash=$2,auth_version=gen_random_uuid() WHERE id=$1")
		.bind(user.id)
		.bind(hash)
		.execute(&mut *tx)
		.await?;
	query("DELETE FROM web_sessions WHERE account_id=$1")
		.bind(user.id)
		.execute(&mut *tx)
		.await?;
	auth::audit(&mut tx, &user, "Parola değiştirildi", &user.id.to_string()).await?;
	tx.commit().await?;
	Ok((
		[(header::SET_COOKIE, auth::cookie_header(auth::COOKIE, "", 0))],
		Redirect::to("/signin"),
	)
		.into_response())
}
async fn update_tenant(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<FarmForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	let name =
		management::valid_name(&form.name).map_err(|_| bad("Çalışma alanı adı geçersiz."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	query("UPDATE tenants SET name=$2 WHERE id=$1")
		.bind(user.tenant)
		.bind(name)
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Çalışma alanı yeniden adlandırıldı",
		&user.tenant.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/account?notice=saved").into_response())
}
async fn export_csv(
	State(state): State<WebState>,
	headers: HeaderMap,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let rows=query("SELECT t.name,s.name AS server,t.sent,t.received,t.max_traffic,t.revoked FROM access_tokens t JOIN servers s ON s.tenant_id=t.tenant_id AND s.id=t.server_id WHERE t.tenant_id=$1 ORDER BY t.name LIMIT 10000").bind(user.tenant).fetch_all(&mut *tx).await?;
	let mut csv = i18n::tr("Anahtar,Sunucu,Gönderilen bayt,Alınan bayt,Kota bayt,İptal") + "\r\n";
	for row in rows {
		csv += &format!(
			"{},{},{},{},{},{}\r\n",
			csv_cell(&row.get::<String, _>("name")),
			csv_cell(&row.get::<String, _>("server")),
			row.get::<i64, _>("sent"),
			row.get::<i64, _>("received"),
			row.get::<i64, _>("max_traffic"),
			row.get::<bool, _>("revoked")
		);
	}
	Ok((
		[
			(header::CONTENT_TYPE, "text/csv; charset=utf-8"),
			(
				header::CONTENT_DISPOSITION,
				"attachment; filename=usage.csv",
			),
		],
		csv,
	)
		.into_response())
}
fn csv_cell(value: &str) -> String {
	let prefix = if value.trim_start().starts_with(['=', '+', '-', '@']) {
		"'"
	} else {
		""
	};
	format!("\"{prefix}{}\"", value.replace('"', "\"\""))
}
async fn events(State(state): State<WebState>, headers: HeaderMap) -> Result<Response, PanelError> {
	require(&state, &headers, None, Permission::Read).await?;
	let ticker = tokio::time::interval(Duration::from_secs(15));
	let stream = futures_util::stream::unfold(
		(state, headers, ticker),
		|(state, headers, mut ticker)| async move {
			ticker.tick().await;
			let user = auth::user(&state.store, &headers).await.ok().flatten()?;
			let data = views::stats(&state.store, user.tenant).await.ok()?;
			Some((
				Ok::<_, Infallible>(Event::default().event("stats").data(data.to_string())),
				(state, headers, ticker),
			))
		},
	);
	Ok(Sse::new(stream)
		.keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
		.into_response())
}
async fn profiles(
	State(state): State<WebState>,
	headers: HeaderMap,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let rows = query(
		"SELECT id,name,is_public,policy FROM access_profiles WHERE tenant_id=$1 ORDER BY name LIMIT 500",
	)
	.bind(user.tenant)
	.fetch_all(&mut *tx)
	.await?;
	let profiles = rows
		.into_iter()
		.map(|r| views::Profile {
			id: r.get("id"),
			name: r.get("name"),
			is_public: r.get("is_public"),
			policy: r.get("policy"),
		})
		.collect();
	Ok(views::profiles(&user, profiles).into_response())
}
#[derive(Deserialize)]
struct ProfileForm {
	#[serde(default)]
	csrf: String,
	name: String,
	#[serde(deserialize_with = "json_text")]
	policy: String,
	#[serde(default)]
	apply_existing: bool,
}
fn parse_policy(text: &str) -> Result<crate::policy::AccessPolicy, PanelError> {
	let policy: crate::policy::AccessPolicy = serde_json::from_str(text)
		.map_err(|_| bad("Politika JSON biçimi veya alan adları geçersiz."))?;
	policy
		.validate()
		.map_err(|_| bad("Politika sınırları veya istemci politikaları geçersiz."))?;
	Ok(policy)
}
async fn add_profile(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<ProfileForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Tokens).await?;
	let name = management::valid_name(&form.name).map_err(|_| bad("Profil adı geçersiz."))?;
	let policy = parse_policy(&form.policy)?;
	let id = Uuid::new_v4();
	let mut tx = state.store.begin(user.tenant).await?;
	query("INSERT INTO access_profiles(tenant_id,id,name,is_public,policy) VALUES($1,$2,$3,$4,$5)")
		.bind(user.tenant)
		.bind(id)
		.bind(name)
		.bind(policy.is_public)
		.bind(serde_json::to_value(policy).map_err(anyhow::Error::from)?)
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Erişim profili oluşturuldu",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/profiles").into_response())
}
async fn edit_profile(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<ProfileForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Tokens).await?;
	let name = management::valid_name(&form.name).map_err(|_| bad("Profil adı geçersiz."))?;
	let policy = parse_policy(&form.policy)?;
	let mut tx = state.store.begin(user.tenant).await?;
	let public: bool = query_scalar(
		"SELECT is_public FROM access_profiles WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or(PanelError(StatusCode::NOT_FOUND, "Profil bulunamadı."))?;
	if public != policy.is_public {
		return Err(bad("Profilin açık/özel türü değiştirilemez."));
	}
	let value = serde_json::to_value(&policy).map_err(anyhow::Error::from)?;
	query("UPDATE access_profiles SET name=$3,policy=$4 WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(name)
		.bind(&value)
		.execute(&mut *tx)
		.await?;
	if form.apply_existing {
		let ids: Vec<Uuid> = query_scalar(
			"SELECT id FROM access_tokens WHERE tenant_id=$1 AND profile_id=$2 ORDER BY id FOR UPDATE",
		)
		.bind(user.tenant)
		.bind(id)
		.fetch_all(&mut *tx)
		.await?;
		query("UPDATE access_tokens t SET policy=$3,max_clients=$4,max_traffic=$5,farm_id=CASE WHEN ($3->>'farmAccess')::boolean THEN (SELECT s.farm_id FROM servers s WHERE s.tenant_id=t.tenant_id AND s.id=t.server_id) ELSE NULL END WHERE tenant_id=$1 AND id=ANY($2)")
			.bind(user.tenant).bind(&ids).bind(value).bind(policy.max_clients).bind(policy.max_total_traffic).execute(&mut *tx).await?;
		query("UPDATE sessions SET closed=true,pending_notify=true WHERE tenant_id=$1 AND token_id=ANY($2) AND NOT closed")
			.bind(user.tenant).bind(ids).execute(&mut *tx).await?;
	}
	auth::audit(
		&mut tx,
		&user,
		"Erişim profili değiştirildi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/profiles").into_response())
}
async fn token_policy(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Tokens).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query(
		"SELECT name,policy,max_clients,max_traffic,group_name,description,customer_id,order_id,support_id FROM access_tokens WHERE tenant_id=$1 AND id=$2",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or(PanelError(StatusCode::NOT_FOUND, "Anahtar bulunamadı."))?;
	let mut policy: crate::policy::AccessPolicy =
		serde_json::from_value(row.get("policy")).map_err(anyhow::Error::from)?;
	policy.max_clients = row.get("max_clients");
	policy.max_total_traffic = row.get("max_traffic");
	Ok(views::token_policy(
		&user,
		id,
		&row.get::<String, _>("name"),
		serde_json::to_value(policy).map_err(anyhow::Error::from)?,
		json!({"name":row.get::<String,_>("name"),"group_name":row.get::<String,_>("group_name"),"description":row.get::<String,_>("description"),"customer_id":row.get::<String,_>("customer_id"),"order_id":row.get::<String,_>("order_id"),"support_id":row.get::<String,_>("support_id")}),
	)
	.into_response())
}
#[derive(Deserialize)]
struct TokenPolicyForm {
	#[serde(default)]
	csrf: String,
	#[serde(deserialize_with = "json_text")]
	policy: String,
	#[serde(default)]
	confirmed: bool,
}
async fn save_token_policy(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<TokenPolicyForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Tokens).await?;
	if !form.confirmed {
		return Err(bad("Etkin oturumların kapanacağını onaylayın."));
	}
	let policy = parse_policy(&form.policy)?;
	let mut tx = state.store.begin(user.tenant).await?;
	let exists: Option<Uuid> =
		query_scalar("SELECT id FROM access_tokens WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?;
	if exists.is_none() {
		return Err(PanelError(StatusCode::NOT_FOUND, "Anahtar bulunamadı."));
	}
	query("UPDATE access_tokens t SET profile_id=NULL,policy=$3,max_clients=$4,max_traffic=$5,farm_id=CASE WHEN ($3->>'farmAccess')::boolean THEN (SELECT s.farm_id FROM servers s WHERE s.tenant_id=t.tenant_id AND s.id=t.server_id) ELSE NULL END WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant).bind(id).bind(serde_json::to_value(&policy).map_err(anyhow::Error::from)?).bind(policy.max_clients).bind(policy.max_total_traffic).execute(&mut *tx).await?;
	query("UPDATE sessions SET closed=true,pending_notify=true WHERE tenant_id=$1 AND token_id=$2 AND NOT closed").bind(user.tenant).bind(id).execute(&mut *tx).await?;
	auth::audit(
		&mut tx,
		&user,
		"Erişim politikası değiştirildi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/access-keys?notice=saved").into_response())
}
async fn token_key(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Tokens).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let token = management::access_key(&mut tx, &state.store.vault, user.tenant, id).await?;
	Ok(secret_response(
		&user,
		"VPN erişim anahtarı",
		"Anahtarı yalnız yetkili VPN kullanıcısıyla paylaşın.",
		&token,
	)
	.into_response())
}

async fn server_routing(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Write).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query(
		"SELECT name,configuration,config_code,management FROM servers WHERE tenant_id=$1 AND id=$2",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let config: serde_json::Value = serde_json::from_slice(&state.store.vault.open(
		&row.get::<Vec<u8>, _>("configuration"),
		&format!("{}:{id}:config", user.tenant),
	)?)
	.map_err(anyhow::Error::from)?;
	let policy: crate::farms::ServerPolicy =
		serde_json::from_value(row.get("management")).map_err(anyhow::Error::from)?;
	if user.json {
		return Ok(axum::Json(json!({"id":id,"base_code":row.get::<String,_>("config_code"),"policy":policy,"advertisement":crate::farms::advertisement(&config)})).into_response());
	}
	Ok(views::routing(
		&user,
		id,
		&row.get::<String, _>("name"),
		&row.get::<String, _>("config_code"),
		serde_json::to_value(policy).map_err(anyhow::Error::from)?,
		crate::farms::advertisement(&config),
	)
	.into_response())
}
#[derive(Deserialize)]
struct RoutingForm {
	#[serde(default)]
	csrf: String,
	base_code: String,
	#[serde(deserialize_with = "json_text")]
	policy: String,
	#[serde(deserialize_with = "json_text")]
	advertisement: String,
	#[serde(default)]
	confirmed: bool,
}
async fn save_routing(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<RoutingForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("Yapılandırma değişikliğinin etkilerini onaylayın."));
	}
	let policy: crate::farms::ServerPolicy =
		serde_json::from_str(&form.policy).map_err(|_| bad("Sunucu politikası geçersiz."))?;
	policy
		.validate()
		.map_err(|_| bad("Sunucu politikası geçersiz."))?;
	let advertisement: serde_json::Value =
		serde_json::from_str(&form.advertisement).map_err(|_| bad("Duyuru ayarları geçersiz."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query(
		"SELECT configuration,config_code FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	if row.get::<String, _>("config_code") != form.base_code {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Ayarlar başka bir işlemle değişmiş. Sayfayı yenileyin.",
		));
	}
	let context = format!("{}:{id}:config", user.tenant);
	let mut config: serde_json::Value = serde_json::from_slice(
		&state
			.store
			.vault
			.open(&row.get::<Vec<u8>, _>("configuration"), &context)?,
	)
	.map_err(anyhow::Error::from)?;
	crate::farms::apply_advertisement(&mut config, &advertisement)
		.map_err(|_| bad("Duyuru ayarları geçersiz."))?;
	let code = Uuid::new_v4().to_string();
	config["configCode"] = code.clone().into();
	query(
		"UPDATE servers SET configuration=$3,config_code=$4,management=$5 WHERE tenant_id=$1 AND id=$2",
	)
	.bind(user.tenant)
	.bind(id)
	.bind(state.store.vault.seal(
		&serde_json::to_vec(&config).map_err(anyhow::Error::from)?,
		&context,
	)?)
	.bind(code)
	.bind(serde_json::to_value(policy).map_err(anyhow::Error::from)?)
	.execute(&mut *tx)
	.await?;
	auth::audit(
		&mut tx,
		&user,
		"Sunucu yönlendirmesi değiştirildi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!("/servers/{id}/routing")).into_response())
}
#[derive(Deserialize)]
struct ConfirmForm {
	#[serde(default)]
	csrf: String,
	#[serde(default)]
	confirmed: bool,
}
async fn create_access_code(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<ConfirmForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Tokens).await?;
	if !form.confirmed {
		return Err(bad("Erişim kodu oluşturmayı onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let exists: bool = query_scalar(
		"SELECT EXISTS(SELECT FROM access_tokens WHERE tenant_id=$1 AND id=$2 AND NOT revoked)",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_one(&mut *tx)
	.await?;
	if !exists {
		return Err(PanelError(StatusCode::NOT_FOUND, "Anahtar bulunamadı."));
	}
	let code = crate::access_codes::generate();
	query("INSERT INTO access_codes(tenant_id,token_id,code_hash) VALUES($1,$2,$3)")
		.bind(user.tenant)
		.bind(id)
		.bind(Sha256::digest(code.as_bytes()).to_vec())
		.execute(&mut *tx)
		.await?;
	auth::audit(&mut tx, &user, "Erişim kodu oluşturuldu", &id.to_string()).await?;
	tx.commit().await?;
	Ok(secret_response(
		&user,
		"Erişim kodu",
		"Bu kod ilgili anahtarın erişimini sağlar. Yalnız yetkili kullanıcıyla paylaşın.",
		&code,
	)
	.into_response())
}
async fn integrations(
	State(state): State<WebState>,
	headers: HeaderMap,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Admin).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let enabled: bool = query_scalar("SELECT EXISTS(SELECT FROM ad_hooks WHERE tenant_id=$1)")
		.bind(user.tenant)
		.fetch_one(&mut *tx)
		.await?;
	Ok(axum::Json(json!({"enabled":enabled})).into_response())
}
async fn configure_ad_hook(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<ConfirmForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	if !form.confirmed {
		return Err(bad("Ödül doğrulama bağlantısını oluşturmayı onaylayın."));
	}
	let credential = format!("{}.{}", user.tenant, auth::nonce());
	let mut tx = state.store.begin(user.tenant).await?;
	query("INSERT INTO ad_hooks(tenant_id,credential_hash) VALUES($1,$2) ON CONFLICT(tenant_id) DO UPDATE SET credential_hash=$2").bind(user.tenant).bind(Sha256::digest(credential.as_bytes()).to_vec()).execute(&mut *tx).await?;
	auth::audit(
		&mut tx,
		&user,
		"Ödül doğrulama bağlantısı oluşturuldu",
		&user.tenant.to_string(),
	)
	.await?;
	tx.commit().await?;
	let settings = json!({"url":format!("{}/api/hooks/ad/{}",state.origin,user.tenant),"method":"POST","authorization":format!("Bearer {credential}"),"body":{"sessionId":12345,"adData":"sid:12345;ad:00000000-0000-0000-0000-000000000001"}});
	Ok(secret_response(&user,"Ödül doğrulama bağlantısı","Bu kimliği yalnız reklam sonucunu doğrulayan güvenilir sunucuya verin. İstemci uygulamasına koymayın.",&serde_json::to_string_pretty(&settings).map_err(anyhow::Error::from)?).into_response())
}

async fn installation(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Write).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query("SELECT name,agent_credential FROM servers WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let name: String = row.get("name");
	let settings = row
		.get::<Option<Vec<u8>>, _>("agent_credential")
		.map(|bytes| -> anyhow::Result<_> {
			let credential = String::from_utf8(
				state
					.store
					.vault
					.open(&bytes, &format!("{}:{id}:agent", user.tenant))?,
			)?;
			Ok(crate::install::settings(&state.origin, &credential))
		})
		.transpose()?;
	let commands = settings.as_ref().map(crate::install::commands);
	query("UPDATE install_jobs SET status='Failed',finished_at=now(),log='Yürütücü tamamlanamadı veya yeniden başlatıldı. Hedefi kontrol edip yeniden deneyin.' WHERE tenant_id=$1 AND server_id=$2 AND ((status='Queued' AND created_at<now()-interval '15 minutes') OR (status='Running' AND started_at<now()-interval '15 minutes'))").bind(user.tenant).bind(id).execute(&mut *tx).await?;
	let jobs=query("SELECT id,status,log,created_at FROM install_jobs WHERE tenant_id=$1 AND server_id=$2 ORDER BY created_at DESC LIMIT 25").bind(user.tenant).bind(id).fetch_all(&mut *tx).await?.into_iter().map(|r|views::InstallJob{id:r.get("id"),status:r.get("status"),log:r.get("log"),time:r.get::<DateTime<Utc>,_>("created_at").to_rfc3339()}).collect();
	tx.commit().await?;
	Ok(if user.json {
		axum::Json(json!({"id":id,"name":name,"jobs":jobs,"settings":settings,"commands":commands}))
			.into_response()
	} else {
		views::ssh_installation(&user, id, &name, jobs).into_response()
	})
}
#[derive(Deserialize)]
struct InstallForm {
	#[serde(default)]
	csrf: String,
	host: String,
	port: u16,
	username: String,
	fingerprint: String,
	#[serde(default)]
	password: String,
	#[serde(default)]
	private_key: String,
	#[serde(default)]
	sudo_password: String,
	#[serde(default)]
	credential: String,
	#[serde(default)]
	confirmed: bool,
}
async fn start_installation(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<InstallForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("SSH kurulumu ve yapılandırma değişikliğini onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query(
		"SELECT credential_hash,agent_credential FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let credential = if !form.credential.is_empty() {
		form.credential
			.trim()
			.strip_prefix("Bearer ")
			.unwrap_or(form.credential.trim())
			.to_owned()
	} else if let Some(blob) = row.get::<Option<Vec<u8>>, _>("agent_credential") {
		String::from_utf8(
			state
				.store
				.vault
				.open(&blob, &format!("{}:{id}:agent", user.tenant))?,
		)
		.map_err(anyhow::Error::from)?
	} else {
		return Err(bad(
			"Eski kaydın bağlantı kimliğini sunucunun appsettings.json dosyasından girin.",
		));
	};
	use subtle::ConstantTimeEq;
	if !bool::from(
		row.get::<Vec<u8>, _>("credential_hash")
			.ct_eq(Sha256::digest(credential.as_bytes()).as_slice()),
	) {
		return Err(bad("Sunucu bağlantı kimliği geçersiz."));
	}
	let parameters = crate::install::SshInstall {
		host: management::normalize_host(&form.host).map_err(|_| bad("SSH adresi geçersiz."))?,
		port: form.port,
		username: form.username,
		fingerprint: form.fingerprint,
		password: form.password,
		private_key: form.private_key,
		sudo_password: form.sudo_password,
		credential,
		origin: state.origin.clone(),
	};
	parameters
		.validate()
		.map_err(|_| bad("SSH adresi, kullanıcı, parmak izi veya kimlik bilgisi geçersiz."))?;
	let count: i64 = query_scalar(
		"SELECT count(*) FROM install_jobs WHERE tenant_id=$1 AND status IN ('Queued','Running')",
	)
	.bind(user.tenant)
	.fetch_one(&mut *tx)
	.await?;
	if count >= 8 {
		return Err(PanelError(
			StatusCode::TOO_MANY_REQUESTS,
			"Çalışma alanında en fazla sekiz kurulum işi sırada olabilir.",
		));
	}
	let active:bool=query_scalar("SELECT EXISTS(SELECT FROM install_jobs WHERE tenant_id=$1 AND server_id=$2 AND status IN ('Queued','Running'))").bind(user.tenant).bind(id).fetch_one(&mut *tx).await?;
	if active {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Bu sunucunun devam eden bir kurulum işi var.",
		));
	}
	let job = Uuid::new_v4();
	query("INSERT INTO install_jobs(tenant_id,id,server_id,actor_id,host,ssh_port,ssh_user) VALUES($1,$2,$3,$4,$5,$6,$7)").bind(user.tenant).bind(job).bind(id).bind(user.id).bind(&parameters.host).bind(i32::from(parameters.port)).bind(&parameters.username).execute(&mut *tx).await?;
	query("UPDATE servers SET agent_credential=$3 WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(state.store.vault.seal(
			parameters.credential.as_bytes(),
			&format!("{}:{id}:agent", user.tenant),
		)?)
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"SSH sunucu kurulumu sıraya alındı",
		&format!("{id}/{job}"),
	)
	.await?;
	tx.commit().await?;
	tokio::spawn(crate::install::launch(
		state.store.clone(),
		user.tenant,
		job,
		parameters,
	));
	Ok(Redirect::to(&format!("/servers/{id}/installation")).into_response())
}
async fn install_status(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Write).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query("SELECT status,log FROM install_jobs WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(StatusCode::NOT_FOUND, "İş bulunamadı."))?;
	Ok(axum::Json(json!({"status":row.get::<String,_>("status"),"label":i18n::tr(&row.get::<String,_>("status")),"log":row.get::<String,_>("log")})).into_response())
}

async fn published_server_token(
	State(state): State<WebState>,
	Path((tenant, server)): Path<(Uuid, Uuid)>,
) -> Result<Response, PanelError> {
	let mut tx = state.store.begin(tenant).await?;
	let bytes: Vec<u8> =
		query_scalar("SELECT configuration FROM servers WHERE tenant_id=$1 AND id=$2")
			.bind(tenant)
			.bind(server)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let config: serde_json::Value = serde_json::from_slice(
		&state
			.store
			.vault
			.open(&bytes, &format!("{tenant}:{server}:config"))?,
	)
	.map_err(anyhow::Error::from)?;
	let token: vpnhood_protocol::ServerToken =
		serde_json::from_value(config["publicServerToken"].clone()).map_err(anyhow::Error::from)?;
	if token.urls.as_ref().is_none_or(Vec::is_empty) {
		return Err(PanelError(StatusCode::NOT_FOUND, "Yayımlama kapalı."));
	}
	let encrypted = token
		.encrypt(&crate::crypto::random::<16>())
		.map_err(anyhow::Error::msg)?;
	Ok((
		[(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
		encrypted,
	)
		.into_response())
}
#[derive(Deserialize)]
struct PublishForm {
	#[serde(default)]
	csrf: String,
}
async fn publish_token(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<PublishForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let bytes: Vec<u8> =
		query_scalar("SELECT configuration FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let context = format!("{}:{id}:config", user.tenant);
	let mut config: serde_json::Value =
		serde_json::from_slice(&state.store.vault.open(&bytes, &context)?)
			.map_err(anyhow::Error::from)?;
	config["publicServerToken"]["urls"] =
		json!([format!("{}/s/{}/{id}", state.origin, user.tenant)]);
	config["publicServerToken"]["ct"] = json!(Utc::now());
	query("UPDATE servers SET configuration=$3 WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(state.store.vault.seal(
			&serde_json::to_vec(&config).map_err(anyhow::Error::from)?,
			&context,
		)?)
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Şifreli sunucu adresi yayımlama etkinleştirildi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!("/servers/{id}/configuration")).into_response())
}

async fn server_certificates(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Write).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row =
		query("SELECT name,configuration,config_code FROM servers WHERE tenant_id=$1 AND id=$2")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let config: serde_json::Value = serde_json::from_slice(&state.store.vault.open(
		&row.get::<Vec<u8>, _>("configuration"),
		&format!("{}:{id}:config", user.tenant),
	)?)
	.map_err(anyhow::Error::from)?;
	if user.json {
		return Ok(axum::Json(json!({"id":id,"base_code":row.get::<String,_>("config_code"),"certificates":crate::certificates::describe(&config)})).into_response());
	}
	Ok(views::certificates(
		&user,
		id,
		&row.get::<String, _>("name"),
		&row.get::<String, _>("config_code"),
		crate::certificates::describe(&config),
	)
	.into_response())
}
#[derive(Deserialize)]
struct CertificateForm {
	#[serde(default)]
	csrf: String,
	base_code: String,
	pfx: String,
	password: String,
	tls_name: String,
	#[serde(default)]
	make_default: bool,
	#[serde(default)]
	confirmed: bool,
}
async fn upload_certificate(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<CertificateForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("Sertifika değişikliğinin etkisini onaylayın."));
	}
	let name = management::normalize_host(&form.tls_name).map_err(|_| bad("TLS adı geçersiz."))?;
	let (certificate, hash) = tokio::task::spawn_blocking(move || {
		crate::certificates::import_pfx(&form.pfx, &form.password, &name)
	})
	.await
	.map_err(|_| bad("PFX işlenemedi."))?
	.map_err(|_| bad("PFX, parola, özel anahtar veya sertifika zamanı geçersiz."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query(
		"SELECT configuration,config_code FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	if row.get::<String, _>("config_code") != form.base_code {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Ayarlar başka bir işlemle değişmiş. Sayfayı yenileyin.",
		));
	}
	let context = format!("{}:{id}:config", user.tenant);
	let mut config: serde_json::Value = serde_json::from_slice(
		&state
			.store
			.vault
			.open(&row.get::<Vec<u8>, _>("configuration"), &context)?,
	)
	.map_err(anyhow::Error::from)?;
	crate::certificates::attach(&mut config, certificate, &hash, form.make_default)
		.map_err(|_| bad("Sertifika listesi veya sınırı geçersiz."))?;
	let code = Uuid::new_v4().to_string();
	config["configCode"] = code.clone().into();
	query("UPDATE servers SET configuration=$3,config_code=$4 WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(state.store.vault.seal(
			&serde_json::to_vec(&config).map_err(anyhow::Error::from)?,
			&context,
		)?)
		.bind(code)
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Sunucu sertifikası yüklendi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!("/servers/{id}/certificates")).into_response())
}
#[derive(Deserialize)]
struct ChallengeForm {
	#[serde(default)]
	csrf: String,
	token: String,
	key_authorization: String,
	#[serde(default)]
	confirmed: bool,
}
async fn set_challenge(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<ChallengeForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed
		|| !(16..=256).contains(&form.token.len())
		|| !form
			.token
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
		|| form.key_authorization.len() > 1024
		|| !form
			.key_authorization
			.starts_with(&format!("{}.", form.token))
		|| !form
			.key_authorization
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
	{
		return Err(bad("HTTP-01 doğrulama verisi veya onayı geçersiz."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let bytes: Vec<u8> =
		query_scalar("SELECT configuration FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let context = format!("{}:{id}:config", user.tenant);
	let mut config: serde_json::Value =
		serde_json::from_slice(&state.store.vault.open(&bytes, &context)?)
			.map_err(anyhow::Error::from)?;
	let code = Uuid::new_v4().to_string();
	config["configCode"] = code.clone().into();
	config["enableHttp01Challenge"] = true.into();
	query("UPDATE servers SET configuration=$3,config_code=$4 WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(state.store.vault.seal(
			&serde_json::to_vec(&config).map_err(anyhow::Error::from)?,
			&context,
		)?)
		.bind(code)
		.execute(&mut *tx)
		.await?;
	query("DELETE FROM acme_challenges WHERE tenant_id=$1 AND server_id=$2 AND expires_at<=now()")
		.bind(user.tenant)
		.bind(id)
		.execute(&mut *tx)
		.await?;
	query("INSERT INTO acme_challenges(tenant_id,server_id,token,key_authorization,expires_at) VALUES($1,$2,$3,$4,now()+interval '15 minutes') ON CONFLICT(tenant_id,server_id,token) DO UPDATE SET key_authorization=$4,expires_at=now()+interval '15 minutes'").bind(user.tenant).bind(id).bind(form.token).bind(form.key_authorization).execute(&mut *tx).await?;
	auth::audit(
		&mut tx,
		&user,
		"HTTP-01 doğrulaması hazırlandı",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!("/servers/{id}/certificates")).into_response())
}

async fn server_profiles(
	State(state): State<WebState>,
	headers: HeaderMap,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let rows=query("SELECT p.id,p.name,p.settings,p.management,p.version,(SELECT count(*) FROM farms f WHERE f.tenant_id=p.tenant_id AND f.server_profile_id=p.id) AS assigned_farms FROM server_profiles p WHERE p.tenant_id=$1 ORDER BY p.name").bind(user.tenant).fetch_all(&mut *tx).await?.into_iter().map(|row|views::ServerProfile{id:row.get("id"),name:row.get("name"),settings:row.get("settings"),management:row.get("management"),version:row.get("version"),assigned_farms:row.get("assigned_farms")}).collect();
	let servers = query("SELECT id,name FROM servers WHERE tenant_id=$1 ORDER BY name")
		.bind(user.tenant)
		.fetch_all(&mut *tx)
		.await?
		.into_iter()
		.map(|r| (r.get::<Uuid, _>("id"), r.get::<String, _>("name")))
		.collect();
	Ok(views::server_profiles(&user, rows, servers).into_response())
}
#[derive(Deserialize)]
struct ServerProfileForm {
	#[serde(default)]
	csrf: String,
	name: String,
	#[serde(default)]
	confirmed: bool,
	#[serde(deserialize_with = "json_text")]
	settings: String,
	#[serde(deserialize_with = "json_text")]
	management: String,
	#[serde(default)]
	version: Option<Uuid>,
}
fn parse_server_profile(
	form: &ServerProfileForm,
) -> Result<(String, serde_json::Value, serde_json::Value), PanelError> {
	let name = management::valid_name(&form.name).map_err(|_| bad("Profil adı geçersiz."))?;
	let settings: serde_json::Value =
		serde_json::from_str(&form.settings).map_err(|_| bad("Ayar JSON’u geçersiz."))?;
	vpnhood_protocol::config::validate(&settings)
		.map_err(|_| bad("Profil sunucu sözleşmesine uymuyor."))?;
	let policy: crate::farms::ServerPolicy =
		serde_json::from_str(&form.management).map_err(|_| bad("Sunucu politikası geçersiz."))?;
	policy
		.validate()
		.map_err(|_| bad("Sunucu politikası geçersiz."))?;
	Ok((
		name,
		settings,
		serde_json::to_value(policy).map_err(anyhow::Error::from)?,
	))
}
async fn add_server_profile(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<ServerProfileForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	let (name, settings, management) = parse_server_profile(&form)?;
	let mut tx = state.store.begin(user.tenant).await?;
	let id = Uuid::new_v4();
	query("INSERT INTO server_profiles(tenant_id,id,name,settings,management,version) VALUES($1,$2,$3,$4,$5,$6)").bind(user.tenant).bind(id).bind(name).bind(settings).bind(management).bind(Uuid::new_v4()).execute(&mut *tx).await?;
	auth::audit(
		&mut tx,
		&user,
		"Sunucu profili oluşturuldu",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/server-profiles").into_response())
}
async fn edit_server_profile(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<ServerProfileForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	let (name, settings, management) = parse_server_profile(&form)?;
	let mut tx = state.store.begin(user.tenant).await?;
	crate::server_profiles::lock(&mut tx, user.tenant).await?;
	let version: Uuid =
		query_scalar("SELECT version FROM server_profiles WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(StatusCode::NOT_FOUND, "Profil bulunamadı."))?;
	if Some(version) != form.version {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Profil değişti. Sayfayı yenileyin.",
		));
	}
	let farms: Vec<Uuid> = query_scalar(
		"SELECT id FROM farms WHERE tenant_id=$1 AND server_profile_id=$2 ORDER BY id FOR SHARE",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_all(&mut *tx)
	.await?;
	if !farms.is_empty() && !form.confirmed {
		return Err(bad("Bağlı gruplardaki sunucuların değişmesini onaylayın."));
	}
	let members=query("SELECT id,configuration,management FROM servers WHERE tenant_id=$1 AND farm_id=ANY($2) ORDER BY id FOR UPDATE").bind(user.tenant).bind(&farms).fetch_all(&mut *tx).await?;
	let profile = crate::server_profiles::Profile {
		settings: settings.clone(),
		management: management.clone(),
	};
	crate::server_profiles::apply(&state.store, &mut tx, user.tenant, members, &profile).await?;
	query("UPDATE server_profiles SET name=$3,settings=$4,management=$5,version=$6 WHERE tenant_id=$1 AND id=$2").bind(user.tenant).bind(id).bind(name).bind(settings).bind(management).bind(Uuid::new_v4()).execute(&mut *tx).await?;
	auth::audit(
		&mut tx,
		&user,
		"Sunucu profili değiştirildi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/server-profiles").into_response())
}
#[derive(Deserialize)]
struct ApplyServerProfileForm {
	#[serde(default)]
	csrf: String,
	version: Uuid,
	servers: String,
	#[serde(default)]
	confirmed: bool,
}
async fn apply_server_profile(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<ApplyServerProfileForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("Sunucu profili uygulamasını onaylayın."));
	}
	let ids: Vec<Uuid> = form
		.servers
		.split_whitespace()
		.map(Uuid::parse_str)
		.collect::<Result<_, _>>()
		.map_err(|_| bad("Sunucu seçimi geçersiz."))?;
	if ids.is_empty() || ids.len() > 100 {
		return Err(bad("Sunucu seçimi geçersiz."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	crate::server_profiles::lock(&mut tx, user.tenant).await?;
	let profile = query(
		"SELECT settings,management,version FROM server_profiles WHERE tenant_id=$1 AND id=$2 FOR SHARE",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_optional(&mut *tx)
	.await?
	.ok_or(PanelError(StatusCode::NOT_FOUND, "Profil bulunamadı."))?;
	if profile.get::<Uuid, _>("version") != form.version {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Profil değişti. Sayfayı yenileyin.",
		));
	}
	let rows = query(
		"SELECT id,configuration FROM servers WHERE tenant_id=$1 AND id=ANY($2) ORDER BY id FOR UPDATE",
	)
	.bind(user.tenant)
	.bind(&ids)
	.fetch_all(&mut *tx)
	.await?;
	if rows.len() != ids.len() {
		return Err(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."));
	}
	for row in rows {
		let server: Uuid = row.get("id");
		let context = format!("{}:{server}:config", user.tenant);
		let mut config: serde_json::Value = serde_json::from_slice(
			&state
				.store
				.vault
				.open(&row.get::<Vec<u8>, _>("configuration"), &context)?,
		)
		.map_err(anyhow::Error::from)?;
		vpnhood_protocol::config::replace(&mut config, profile.get("settings"))
			.map_err(|_| bad("Profil sunucu sözleşmesine uymuyor."))?;
		let code = Uuid::new_v4().to_string();
		config["configCode"] = json!(code);
		query(
			"UPDATE servers SET configuration=$3,config_code=$4,management=$5 WHERE tenant_id=$1 AND id=$2",
		)
		.bind(user.tenant)
		.bind(server)
		.bind(state.store.vault.seal(
			&serde_json::to_vec(&config).map_err(anyhow::Error::from)?,
			&context,
		)?)
		.bind(code)
		.bind(profile.get::<serde_json::Value, _>("management"))
		.execute(&mut *tx)
		.await?;
	}
	auth::audit(
		&mut tx,
		&user,
		"Sunucu profili topluca uygulandı",
		&format!("{id}/{}", ids.len()),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/servers").into_response())
}

#[derive(Deserialize)]
struct ReportQuery {
	#[serde(default = "default_report_hours")]
	hours: i32,
	#[serde(default)]
	server: String,
}
fn default_report_hours() -> i32 {
	24
}
async fn reports(
	State(state): State<WebState>,
	headers: HeaderMap,
	Query(filter): Query<ReportQuery>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	if ![1, 24, 48, 72, 168, 744].contains(&filter.hours) {
		return Err(bad("Rapor dönemi geçersiz."));
	}
	let server = optional_uuid(&filter.server)?;
	let mut tx = state.store.begin(user.tenant).await?;
	let servers: Vec<(Uuid, String)> =
		query("SELECT id,name FROM servers WHERE tenant_id=$1 ORDER BY name")
			.bind(user.tenant)
			.fetch_all(&mut *tx)
			.await?
			.into_iter()
			.map(|r| (r.get("id"), r.get("name")))
			.collect();
	if server.is_some_and(|id| !servers.iter().any(|(s, _)| *s == id)) {
		return Err(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."));
	}
	// Aggregate in PostgreSQL so a long period over many servers remains bounded.
	let samples=query("WITH selected AS (SELECT date_bin(make_interval(secs=>$4),created_at,timestamptz '2000-01-01') AS bucket,status FROM server_samples WHERE tenant_id=$1 AND ($2::uuid IS NULL OR server_id=$2) AND created_at>now()-make_interval(hours=>$3)) SELECT bucket,jsonb_build_object('cpuUsage',avg(CASE WHEN jsonb_typeof(status#>'{cpuUsage}')='number' THEN greatest(0,least(1e15,(status#>'{cpuUsage}')::text::numeric)) END),'availableMemory',avg(CASE WHEN jsonb_typeof(status#>'{availableMemory}')='number' THEN greatest(0,least(1e15,(status#>'{availableMemory}')::text::numeric)) END),'sessionCount',avg(CASE WHEN jsonb_typeof(status#>'{sessionCount}')='number' THEN greatest(0,least(1e15,(status#>'{sessionCount}')::text::numeric)) END),'tunnelSpeed',jsonb_build_object('sent',avg(CASE WHEN jsonb_typeof(status#>'{tunnelSpeed,sent}')='number' THEN greatest(0,least(1e15,(status#>'{tunnelSpeed,sent}')::text::numeric)) END),'received',avg(CASE WHEN jsonb_typeof(status#>'{tunnelSpeed,received}')='number' THEN greatest(0,least(1e15,(status#>'{tunnelSpeed,received}')::text::numeric)) END))) AS status FROM selected GROUP BY bucket ORDER BY bucket").bind(user.tenant).bind(server).bind(filter.hours).bind((filter.hours*3600/744).max(60)).fetch_all(&mut *tx).await?.into_iter().map(|row|crate::reports::Sample{time:row.get("bucket"),status:row.get("status")}).collect::<Vec<_>>();
	let countries=query("SELECT coalesce(metadata->>'clientCountry','?') AS country,count(DISTINCT client_hash) AS devices FROM sessions WHERE tenant_id=$1 AND ($2::uuid IS NULL OR server_id=$2) AND created_at>now()-make_interval(hours=>$3) GROUP BY country ORDER BY devices DESC LIMIT 256").bind(user.tenant).bind(server).bind(filter.hours).fetch_all(&mut *tx).await?.into_iter().map(|r|(r.get::<String,_>("country"),r.get::<i64,_>("devices"))).collect();
	let range = samples
		.first()
		.zip(samples.last())
		.map(|(a, b)| {
			format!(
				"{} — {}",
				a.time
					.with_timezone(&chrono::FixedOffset::east_opt(10800).expect("fixed offset"))
					.format("%d.%m.%Y %H:%M"),
				b.time
					.with_timezone(&chrono::FixedOffset::east_opt(10800).expect("fixed offset"))
					.format("%d.%m.%Y %H:%M")
			)
		})
		.unwrap_or_default();
	if user.json {
		return Ok(axum::Json(json!({"servers":servers,"server":server,"hours":filter.hours,"samples":samples,"countries":countries,"range":range})).into_response());
	}
	Ok(views::reports(
		&user,
		servers,
		server,
		filter.hours,
		crate::reports::charts(&samples),
		countries,
		range,
	)
	.into_response())
}

async fn download_token(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Tokens).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let key = management::access_key(&mut tx, &state.store.vault, user.tenant, id).await?;
	Ok((
		[
			(header::CONTENT_TYPE, "text/plain; charset=utf-8".to_owned()),
			(
				header::CONTENT_DISPOSITION,
				format!("attachment; filename=hoodmin-{id}.vh"),
			),
		],
		key,
	)
		.into_response())
}
#[derive(Deserialize)]
struct TokenDetailsForm {
	#[serde(default)]
	csrf: String,
	name: String,
	group_name: String,
	description: String,
	customer_id: String,
	order_id: String,
	support_id: String,
}
async fn save_token_details(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<TokenDetailsForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Tokens).await?;
	let name = management::valid_name(&form.name).map_err(|_| bad("Anahtar adı geçersiz."))?;
	for (value, max) in [
		(&form.group_name, 120),
		(&form.description, 2000),
		(&form.customer_id, 128),
		(&form.order_id, 128),
		(&form.support_id, 128),
	] {
		if value.len() > max
			|| value
				.chars()
				.any(|c| c.is_control() && c != '\n' && c != '\t')
		{
			return Err(bad("Anahtar bilgileri geçersiz."));
		}
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let affected=query("UPDATE access_tokens SET name=$3,group_name=$4,description=$5,customer_id=$6,order_id=$7,support_id=$8 WHERE tenant_id=$1 AND id=$2").bind(user.tenant).bind(id).bind(name).bind(form.group_name).bind(form.description).bind(form.customer_id).bind(form.order_id).bind(form.support_id).execute(&mut *tx).await?.rows_affected();
	if affected == 0 {
		return Err(PanelError(StatusCode::NOT_FOUND, "Anahtar bulunamadı."));
	}
	auth::audit(
		&mut tx,
		&user,
		"Anahtar bilgileri değiştirildi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/access-keys").into_response())
}

async fn bots(State(state): State<WebState>, headers: HeaderMap) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Admin).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let bots=query("SELECT b.id,b.name,b.expires_at,b.revoked,m.role FROM bots b JOIN memberships m ON m.tenant_id=b.tenant_id AND m.account_id=b.id WHERE b.tenant_id=$1 ORDER BY b.created_at DESC LIMIT 200").bind(user.tenant).fetch_all(&mut *tx).await?.into_iter().map(|r|views::Bot{id:r.get("id"),name:r.get("name"),role:r.get("role"),expires:r.get::<DateTime<Utc>,_>("expires_at").to_rfc3339(),revoked:r.get("revoked")}).collect();
	Ok(views::bots(&user, bots).into_response())
}
#[derive(Deserialize)]
struct BotForm {
	#[serde(default)]
	csrf: String,
	name: String,
	role: String,
	lifetime_days: i32,
	#[serde(default)]
	confirmed: bool,
}
async fn create_bot(
	State(state): State<WebState>,
	headers: HeaderMap,
	Form(form): Form<BotForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	if !form.confirmed {
		return Err(bad("Botun yetkilerini ve erişim süresini onaylayın."));
	}
	if !["admin", "operator", "token_writer", "viewer"].contains(&form.role.as_str())
		|| !(1..=365).contains(&form.lifetime_days)
	{
		return Err(bad("Bot rolü veya süresi geçersiz."));
	}
	let name = management::valid_name(&form.name).map_err(|_| bad("Bot adı geçersiz."))?;
	let id = Uuid::new_v4();
	let key = format!("hmb.{}.{id}.{}", user.tenant, auth::nonce());
	let expires = Utc::now() + chrono::Duration::days(i64::from(form.lifetime_days));
	let mut tx = state.store.begin(user.tenant).await?;
	query("SELECT id FROM tenants WHERE id=$1 FOR UPDATE")
		.bind(user.tenant)
		.fetch_one(&mut *tx)
		.await?;
	let count: i64 = query_scalar(
		"SELECT count(*) FROM bots WHERE tenant_id=$1 AND NOT revoked AND expires_at>now()",
	)
	.bind(user.tenant)
	.fetch_one(&mut *tx)
	.await?;
	if count >= 100 {
		return Err(bad("En fazla 100 etkin bot olabilir."));
	}
	auth::insert_account(
		&mut tx,
		user.tenant,
		id,
		&format!("bot.{id}@hoodmin.invalid"),
		"!locked-bot",
		&form.role,
	)
	.await?;
	query("INSERT INTO bots(tenant_id,id,name,credential_hash,expires_at) VALUES($1,$2,$3,$4,$5)")
		.bind(user.tenant)
		.bind(id)
		.bind(name)
		.bind(Sha256::digest(key.as_bytes()).to_vec())
		.bind(expires)
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Bot oluşturuldu",
		&format!("{id}/{}", form.role),
	)
	.await?;
	tx.commit().await?;
	Ok(secret_response(&user,"Bot API anahtarı","Bu anahtar botun seçilen yetkileriyle işlem yapar. Yalnız bu ekranda gösterilir; güvenli saklayın.",&serde_json::to_string_pretty(&json!({"id":id,"authorization":format!("Bearer {key}"),"baseUrl":format!("{}/api/manage",state.origin),"role":form.role,"expiresAt":expires})).map_err(anyhow::Error::from)?))
}
async fn revoke_bot(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<ConfirmForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	if !form.confirmed {
		return Err(bad("Bot erişimini iptal etmeyi onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let changed = query("UPDATE bots SET revoked=true WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.execute(&mut *tx)
		.await?
		.rows_affected();
	if changed == 0 {
		return Err(PanelError(StatusCode::NOT_FOUND, "Bot bulunamadı."));
	}
	query("UPDATE accounts SET active=false WHERE id=$1")
		.bind(id)
		.execute(&mut *tx)
		.await?;
	auth::audit(&mut tx, &user, "Bot erişimi iptal edildi", &id.to_string()).await?;
	tx.commit().await?;
	Ok(Redirect::to("/bots").into_response())
}

fn json_text<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
	let value = serde_json::Value::deserialize(deserializer)?;
	Ok(value
		.as_str()
		.map(str::to_owned)
		.unwrap_or_else(|| value.to_string()))
}
fn api_result(result: Result<Response, PanelError>) -> Response {
	match result {
		Err(PanelError(code, message)) => {
			(code, axum::Json(json!({"error":message}))).into_response()
		}
		Ok(response) if response.status().is_redirection() => {
			let location = response
				.headers()
				.get(header::LOCATION)
				.and_then(|v| v.to_str().ok())
				.map(str::to_owned);
			let mut result = (
				StatusCode::ACCEPTED,
				axum::Json(json!({"status":"accepted","location":location})),
			)
				.into_response();
			for cookie in response.headers().get_all(header::SET_COOKIE) {
				result
					.headers_mut()
					.append(header::SET_COOKIE, cookie.clone());
			}
			result
		}
		Ok(response)
			if response
				.headers()
				.get(header::CONTENT_TYPE)
				.and_then(|v| v.to_str().ok())
				.is_some_and(|v| v.starts_with("text/html")) =>
		{
			(
				response.status(),
				axum::Json(if response.status().is_success() {
					json!({"status":"ok"})
				} else {
					json!({"error":"İstek tamamlanamadı."})
				}),
			)
				.into_response()
		}
		Ok(response) => response,
	}
}
async fn api_preflight(state: &WebState, headers: &HeaderMap) -> Result<(), PanelError> {
	if auth::user(&state.store, headers).await?.is_none() {
		return Err(PanelError(
			StatusCode::UNAUTHORIZED,
			"Geçerli oturum veya bot API anahtarı gerekli.",
		));
	}
	Ok(())
}
macro_rules! json_write {
	($name:ident,$form:ty,$handler:ident) => {
		async fn $name(
			State(state): State<WebState>,
			headers: HeaderMap,
			axum::Json(form): axum::Json<$form>,
		) -> Response {
			if let Err(error) = api_preflight(&state, &headers).await {
				return api_result(Err(error));
			}
			api_result($handler(State(state), headers, Form(form)).await)
		}
	};
	($name:ident,$id:ty,$form:ty,$handler:ident) => {
		async fn $name(
			State(state): State<WebState>,
			headers: HeaderMap,
			Path(id): Path<$id>,
			axum::Json(form): axum::Json<$form>,
		) -> Response {
			if let Err(error) = api_preflight(&state, &headers).await {
				return api_result(Err(error));
			}
			api_result($handler(State(state), headers, Path(id), Form(form)).await)
		}
	};
}
macro_rules! json_read {
	($name:ident,$id:ty,$handler:ident) => {
		async fn $name(
			State(state): State<WebState>,
			headers: HeaderMap,
			Path(id): Path<$id>,
		) -> Response {
			if let Err(error) = api_preflight(&state, &headers).await {
				return api_result(Err(error));
			}
			api_result($handler(State(state), headers, Path(id)).await)
		}
	};
}
json_write!(api_logout, CsrfForm, logout);
json_write!(api_password, PasswordForm, change_password);
json_write!(api_add_server, ServerForm, add_server);
json_write!(api_add_farm, FarmForm, add_farm);
json_write!(
	api_farm_publication,
	Uuid,
	FarmPublicationForm,
	enable_farm_publication
);
json_write!(
	api_farm_certificates,
	Uuid,
	CertificateForm,
	upload_farm_certificate
);
json_write!(api_edit_server, Uuid, EditServerForm, edit_server);
json_write!(api_remove_server, Uuid, RemoveServerForm, remove_server);
json_read!(api_get_server_removal, Uuid, server_removal);
json_write!(
	api_configuration,
	Uuid,
	ConfigurationForm,
	save_configuration
);
json_write!(api_routing, Uuid, RoutingForm, save_routing);
json_write!(api_certificates, Uuid, CertificateForm, upload_certificate);
json_write!(api_challenge, Uuid, ChallengeForm, set_challenge);
json_write!(api_publish, Uuid, PublishForm, publish_token);
json_write!(api_install, Uuid, InstallForm, start_installation);
json_write!(api_rotate, Uuid, RotateCredentialForm, rotate_credential);
json_write!(api_add_tokens, TokenForm, add_tokens);
json_write!(api_bulk_tokens, BulkForm, bulk_tokens);
json_write!(api_token_policy, Uuid, TokenPolicyForm, save_token_policy);
json_write!(
	api_token_details,
	Uuid,
	TokenDetailsForm,
	save_token_details
);
json_write!(api_access_code, Uuid, ConfirmForm, create_access_code);
json_write!(api_close_session, i64, CsrfForm, close_session);
json_write!(api_add_profile, ProfileForm, add_profile);
json_write!(api_edit_profile, Uuid, ProfileForm, edit_profile);
json_write!(
	api_add_server_profile,
	ServerProfileForm,
	add_server_profile
);
json_write!(
	api_edit_server_profile,
	Uuid,
	ServerProfileForm,
	edit_server_profile
);
json_write!(
	api_apply_server_profile,
	Uuid,
	ApplyServerProfileForm,
	apply_server_profile
);
json_write!(api_add_user, UserForm, add_user);
json_write!(api_edit_user, Uuid, EditUserForm, edit_user);
json_write!(api_tenant, FarmForm, update_tenant);
json_write!(api_integration, ConfirmForm, configure_ad_hook);
json_write!(api_add_bot, BotForm, create_bot);
json_write!(api_revoke_bot, Uuid, ConfirmForm, revoke_bot);
json_read!(api_get_farm_publication, Uuid, farm_publication);
json_read!(api_get_destination, Uuid, destination_edit);
json_read!(api_get_token_policy, Uuid, token_policy);
json_read!(api_get_routing, Uuid, server_routing);
json_read!(api_get_certificates, Uuid, server_certificates);
json_read!(api_get_installation, Uuid, installation);
json_read!(api_get_configuration, Uuid, server_configuration);
json_read!(api_get_credential, Uuid, confirm_credential);
json_read!(api_get_farm_certificates, Uuid, farm_certificates);
json_read!(api_get_key, Uuid, token_key);
json_read!(api_download_key, Uuid, download_token);
json_read!(api_install_status, Uuid, install_status);
macro_rules! json_list {
	($name:ident,$resource:literal) => {
		async fn $name(
			State(state): State<WebState>,
			headers: HeaderMap,
			Query(filter): Query<ApiListQuery>,
		) -> Response {
			api_list(
				State(state),
				headers,
				Path($resource.to_owned()),
				Query(filter),
			)
			.await
		}
	};
}
json_list!(api_servers, "servers");
json_list!(api_tokens, "tokens");
json_list!(api_sessions, "sessions");
json_list!(api_farms, "farms");
json_list!(api_profiles, "profiles");
json_list!(api_server_profiles, "server-profiles");
json_list!(api_users, "users");
json_list!(api_bots, "bots");
async fn api_notifications(State(state): State<WebState>, headers: HeaderMap) -> Response {
	api_result(
		async {
			api_preflight(&state, &headers).await?;
			let user = require(&state, &headers, None, Permission::Admin).await?;
			Ok(axum::Json(crate::notifications::list(&state.store, &user).await?).into_response())
		}
		.await,
	)
}
async fn api_notification_save(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	axum::Json(form): axum::Json<crate::notifications::Change>,
) -> Response {
	api_result(
		async {
			api_preflight(&state, &headers).await?;
			let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
			if !form.confirmed || !(1..=120).contains(&form.name.trim().len()) {
				return Err(bad("Bildirim adı veya açık onay geçersiz."));
			}
			if let Some(target) = &form.target {
				target.validate().map_err(|_| {
					bad(
						"Bildirim hedefi geçersiz. Genel HTTPS veya doğrulanmış SMTPS hedefi kullanın.",
					)
				})?;
			}
			let result = crate::notifications::save(&state.store, &user, id, form)
				.await
				.map_err(|error| {
					if error.is::<crate::notifications::Conflict>() {
						PanelError(
							StatusCode::CONFLICT,
							"Bildirim hedefi değişti; listeyi yenileyin.",
						)
					} else {
						error.into()
					}
				})?;
			Ok(axum::Json(result).into_response())
		}
		.await,
	)
}
async fn api_notification_test(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	axum::Json(form): axum::Json<ConfirmForm>,
) -> Response {
	api_result(
		async {
			api_preflight(&state, &headers).await?;
			let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
			if !form.confirmed {
				return Err(bad("Bildirim sınamasını onaylayın."));
			}
			Ok(
				axum::Json(crate::notifications::test(&state.store, &user, id).await?)
					.into_response(),
			)
		}
		.await,
	)
}
static SCHEMA: tokio::sync::OnceCell<serde_json::Value> = tokio::sync::OnceCell::const_new();
async fn api_schema(State(state): State<WebState>, headers: HeaderMap) -> Response {
	api_result(async {
		api_preflight(&state,&headers).await?;
		let value=SCHEMA.get_or_try_init(||async {
			let settings=tokio::task::spawn_blocking(||management::make_config("vpn.example.invalid",443)).await.map_err(|_|bad("Şema hazırlanamadı."))??;
			Ok::<_,PanelError>(json!({"policy":crate::policy::AccessPolicy::default(),"management":crate::farms::ServerPolicy::default(),"settings":vpnhood_protocol::config::editable(&settings),"catalog":serde_json::from_str::<serde_json::Value>(vpnhood_protocol::config::CATALOG).map_err(anyhow::Error::from)?}))
		}).await?;
		Ok(axum::Json(value.clone()).into_response())
	}.await)
}

async fn api_integrations(State(state): State<WebState>, headers: HeaderMap) -> Response {
	api_result(integrations(State(state), headers).await)
}
async fn api_json(mut request: axum::extract::Request, next: Next) -> Response {
	request.headers_mut().insert(
		header::ACCEPT,
		header::HeaderValue::from_static("application/json"),
	);
	let response = next.run(request).await;
	if response.status().is_redirection() {
		return (
			StatusCode::UNAUTHORIZED,
			axum::Json(json!({"error":"Geçerli oturum gerekli."})),
		)
			.into_response();
	}
	response
}
fn management_api() -> Router<WebState> {
	Router::new()
		.route("/schema", get(api_schema))
		.route("/events", get(events))
		.route("/notifications", get(api_notifications))
		.route("/notifications/{id}", post(api_notification_save))
		.route("/notifications/{id}/test", post(api_notification_test))
		.route("/login", get(api_login_form).post(api_login))
		.route(
			"/login/passkey/start",
			post(account_security::authentication_start),
		)
		.route(
			"/login/passkey/finish",
			post(account_security::authentication_finish),
		)
		.route("/account/security", get(account_security::status))
		.route(
			"/account/security/totp/{action}",
			post(account_security::factor),
		)
		.route(
			"/account/security/passkeys/start",
			post(account_security::registration_start),
		)
		.route(
			"/account/security/passkeys/finish",
			post(account_security::registration_finish),
		)
		.route(
			"/account/security/passkeys/{id}/remove",
			post(account_security::passkey_remove),
		)
		.route("/me", get(api_me))
		.route("/logout", post(api_logout))
		.route("/password", post(api_password))
		.route("/dashboard", get(dashboard))
		.route("/views/{page}", get(page))
		.route("/views/profiles", get(profiles))
		.route("/views/server-profiles", get(server_profiles))
		.route("/views/bots", get(bots))
		.route("/reports", get(reports))
		.route("/usage.csv", get(export_csv))
		.route("/servers", get(api_servers).post(api_add_server))
		.route("/servers/{id}", post(api_edit_server))
		.route(
			"/servers/{id}/remove",
			get(api_get_server_removal).post(api_remove_server),
		)
		.route(
			"/servers/{id}/configuration",
			get(api_get_configuration).post(api_configuration),
		)
		.route(
			"/servers/{id}/routing",
			get(api_get_routing).post(api_routing),
		)
		.route(
			"/servers/{id}/certificates",
			get(api_get_certificates).post(api_certificates),
		)
		.route("/servers/{id}/challenge", post(api_challenge))
		.route("/servers/{id}/publish", post(api_publish))
		.route(
			"/servers/{id}/installation",
			get(api_get_installation).post(api_install),
		)
		.route(
			"/servers/{id}/credential",
			get(api_get_credential).post(api_rotate),
		)
		.route("/install-jobs/{id}", get(api_install_status))
		.route("/farms", get(api_farms).post(api_add_farm))
		.route(
			"/farms/{id}/destinations",
			get(api_destinations).post(api_destination_create),
		)
		.route("/farms/{id}/push", post(api_destinations_push_all))
		.route(
			"/publications/{id}",
			get(api_get_destination).post(api_destination_update),
		)
		.route("/publications/{id}/push", post(api_destination_push))
		.route("/publications/{id}/remove", post(api_destination_remove))
		.route(
			"/farms/{id}/publication",
			get(api_get_farm_publication).post(api_farm_publication),
		)
		.route(
			"/farms/{id}/certificates",
			get(api_get_farm_certificates).post(api_farm_certificates),
		)
		.route("/tokens", get(api_tokens).post(api_add_tokens))
		.route("/tokens/bulk", post(api_bulk_tokens))
		.route(
			"/tokens/{id}/policy",
			get(api_get_token_policy).post(api_token_policy),
		)
		.route("/tokens/{id}/details", post(api_token_details))
		.route("/tokens/{id}/access-code", post(api_access_code))
		.route(
			"/tokens/{id}/access-codes/clear",
			post(removal::clear_codes),
		)
		.route("/{resource}/{id}/remove", post(removal::remove))
		.route(
			"/{resource}/{id}/certificates/remove",
			post(removal::certificate),
		)
		.route("/tokens/{id}/key", get(api_get_key))
		.route("/tokens/{id}/download", get(api_download_key))
		.route("/sessions", get(api_sessions))
		.route("/sessions/{id}/close", post(api_close_session))
		.route("/profiles", get(api_profiles).post(api_add_profile))
		.route("/profiles/{id}", post(api_edit_profile))
		.route(
			"/server-profiles",
			get(api_server_profiles).post(api_add_server_profile),
		)
		.route("/server-profiles/{id}", post(api_edit_server_profile))
		.route(
			"/servers/{id}/autosign",
			get(api_autosign).post(api_save_autosign),
		)
		.route(
			"/farms/{id}/server-profile",
			get(api_farm_server_profile).post(api_assign_farm_server_profile),
		)
		.route(
			"/server-profiles/{id}/apply",
			post(api_apply_server_profile),
		)
		.route("/users", get(api_users).post(api_add_user))
		.route("/users/{id}", post(api_edit_user))
		.route("/tenant", post(api_tenant))
		.route("/integrations", get(api_integrations).post(api_integration))
		.route("/integrations/remove", post(removal::integration))
		.route("/bots", get(api_bots).post(api_add_bot))
		.route("/bots/{id}/revoke", post(api_revoke_bot))
		.layer(middleware::from_fn(api_json))
}
#[derive(Deserialize)]
struct ApiListQuery {
	#[serde(default)]
	p: i64,
}
async fn api_list(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(resource): Path<String>,
	Query(filter): Query<ApiListQuery>,
) -> Response {
	api_result(api_list_result(state, headers, resource, filter).await)
}
async fn api_list_result(
	state: WebState,
	headers: HeaderMap,
	resource: String,
	filter: ApiListQuery,
) -> Result<Response, PanelError> {
	api_preflight(&state, &headers).await?;
	if !(0..=10000).contains(&filter.p) {
		return Err(bad("Arama veya sayfa numarası geçersiz."));
	}
	let user = require(
		&state,
		&headers,
		None,
		if ["users", "bots"].contains(&resource.as_str()) {
			Permission::Admin
		} else {
			Permission::Read
		},
	)
	.await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let query = match resource.as_str() {
		"servers" => {
			"SELECT jsonb_build_object('id',id,'name',name,'farm_id',farm_id,'paused',paused,'last_seen',last_seen,'config_code',config_code,'management',management,'status',status) AS item FROM servers WHERE tenant_id=$1 ORDER BY id LIMIT 101 OFFSET $2"
		}
		"tokens" => {
			"SELECT jsonb_build_object('id',id,'name',name,'server_id',server_id,'farm_id',farm_id,'profile_id',profile_id,'policy',policy,'revoked',revoked,'sent',sent,'received',received,'cycle_sent',cycle_sent,'cycle_received',cycle_received,'expires_at',expires_at,'max_clients',max_clients,'max_traffic',max_traffic,'description',description,'group_name',group_name,'support_id',support_id,'customer_id',customer_id,'order_id',order_id,'access_code_count',(SELECT count(*) FROM access_codes c WHERE c.tenant_id=access_tokens.tenant_id AND c.token_id=access_tokens.id)) AS item FROM access_tokens WHERE tenant_id=$1 ORDER BY id LIMIT 101 OFFSET $2"
		}
		"sessions" => {
			"SELECT jsonb_build_object('id',id,'server_id',server_id,'token_id',token_id,'created_at',created_at,'closed',closed,'decision',decision,'expires_at',expires_at,'country',metadata->>'clientCountry') AS item FROM sessions WHERE tenant_id=$1 ORDER BY id DESC LIMIT 101 OFFSET $2"
		}
		"profiles" => {
			"SELECT jsonb_build_object('id',id,'name',name,'is_public',is_public,'policy',policy) AS item FROM access_profiles WHERE tenant_id=$1 ORDER BY id LIMIT 101 OFFSET $2"
		}
		"server-profiles" => {
			"SELECT jsonb_build_object('id',id,'name',name,'settings',settings,'management',management,'version',version) AS item FROM server_profiles WHERE tenant_id=$1 ORDER BY id LIMIT 101 OFFSET $2"
		}
		"farms" => {
			"SELECT jsonb_build_object('id',id,'name',name,'management',management,'publication_origin',publication_origin,'version',version) AS item FROM farms WHERE tenant_id=$1 ORDER BY id LIMIT 101 OFFSET $2"
		}
		"bots" => {
			"SELECT jsonb_build_object('id',b.id,'name',b.name,'role',m.role,'revoked',b.revoked,'expires_at',b.expires_at) AS item FROM bots b JOIN memberships m ON m.tenant_id=b.tenant_id AND m.account_id=b.id WHERE b.tenant_id=$1 ORDER BY b.id LIMIT 101 OFFSET $2"
		}
		"users" => {
			"SELECT jsonb_build_object('id',a.id,'email',a.email,'active',a.active,'role',m.role) AS item FROM memberships m JOIN accounts a ON a.id=m.account_id WHERE m.tenant_id=$1 AND NOT EXISTS(SELECT FROM bots b WHERE b.tenant_id=m.tenant_id AND b.id=a.id) ORDER BY a.id LIMIT 101 OFFSET $2"
		}
		_ => return Err(PanelError(StatusCode::NOT_FOUND, "API kaynağı bulunamadı.")),
	};
	let mut rows = sqlx_core::query::query(query)
		.bind(user.tenant)
		.bind(filter.p * 100)
		.fetch_all(&mut *tx)
		.await?
		.into_iter()
		.map(|r| r.get::<serde_json::Value, _>("item"))
		.collect::<Vec<_>>();
	let more = rows.len() > 100;
	rows.truncate(100);
	Ok(axum::Json(json!({"items":rows,"page":filter.p,"hasMore":more})).into_response())
}

json_read!(api_farm_server_profile, Uuid, farm_server_profile);
json_write!(
	api_assign_farm_server_profile,
	Uuid,
	FarmServerProfileForm,
	assign_farm_server_profile
);
#[derive(Deserialize)]
struct FarmServerProfileForm {
	#[serde(default)]
	csrf: String,
	version: Uuid,
	#[serde(default)]
	profile: String,
	profile_version: Option<Uuid>,
	#[serde(default)]
	confirmed: bool,
}
async fn farm_server_profile(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let farm=query("SELECT name,version,server_profile_id,(SELECT count(*) FROM servers s WHERE s.tenant_id=f.tenant_id AND s.farm_id=f.id) AS members FROM farms f WHERE tenant_id=$1 AND id=$2").bind(user.tenant).bind(id).fetch_optional(&mut *tx).await?.ok_or(PanelError(StatusCode::NOT_FOUND,"Sunucu grubu bulunamadı."))?;
	let profiles =
		query("SELECT id,name,version FROM server_profiles WHERE tenant_id=$1 ORDER BY name")
			.bind(user.tenant)
			.fetch_all(&mut *tx)
			.await?
			.into_iter()
			.map(|r| {
				(
					r.get::<Uuid, _>("id"),
					r.get::<String, _>("name"),
					r.get::<Uuid, _>("version"),
				)
			})
			.collect::<Vec<_>>();
	if user.json {
		return Ok(axum::Json(json!({"id":id,"name":farm.get::<String,_>("name"),"version":farm.get::<Uuid,_>("version"),"profile":farm.get::<Option<Uuid>,_>("server_profile_id"),"members":farm.get::<i64,_>("members"),"profiles":profiles.iter().map(|(id,name,version)|json!({"id":id,"name":name,"version":version})).collect::<Vec<_>>()})).into_response());
	}
	Ok(views::farm_server_profile(
		&user,
		id,
		&farm.get::<String, _>("name"),
		farm.get("version"),
		farm.get("server_profile_id"),
		farm.get("members"),
		profiles,
	)
	.into_response())
}
async fn assign_farm_server_profile(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<FarmServerProfileForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("Bağlı gruplardaki sunucuların değişmesini onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	crate::server_profiles::lock(&mut tx, user.tenant).await?;
	let version: Uuid =
		query_scalar("SELECT version FROM farms WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(
				StatusCode::NOT_FOUND,
				"Sunucu grubu bulunamadı.",
			))?;
	if version != form.version {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Grup değişti. Sayfayı yenileyin.",
		));
	}
	let profile_id = optional_uuid(&form.profile)?;
	if let Some(profile_id) = profile_id {
		let row = query(
			"SELECT settings,management,version FROM server_profiles WHERE tenant_id=$1 AND id=$2 FOR SHARE",
		)
		.bind(user.tenant)
		.bind(profile_id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(StatusCode::NOT_FOUND, "Profil bulunamadı."))?;
		if form.profile_version != Some(row.get::<Uuid, _>("version")) {
			return Err(PanelError(
				StatusCode::CONFLICT,
				"Profil değişti. Sayfayı yenileyin.",
			));
		}
		let members=query("SELECT id,configuration,management FROM servers WHERE tenant_id=$1 AND farm_id=$2 ORDER BY id FOR UPDATE").bind(user.tenant).bind(id).fetch_all(&mut *tx).await?;
		let profile = crate::server_profiles::Profile {
			settings: row.get("settings"),
			management: row.get("management"),
		};
		crate::server_profiles::apply(&state.store, &mut tx, user.tenant, members, &profile)
			.await?;
	}
	query("UPDATE farms SET server_profile_id=$3,version=$4 WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(profile_id)
		.bind(Uuid::new_v4())
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Grup sunucu profili ataması değiştirildi",
		&format!("{id}/{}", form.profile),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!("/farms/{id}/server-profile")).into_response())
}

async fn farm_publication(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row =
		query("SELECT name,publication_origin,version FROM farms WHERE tenant_id=$1 AND id=$2")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(
				StatusCode::NOT_FOUND,
				"Sunucu grubu bulunamadı.",
			))?;
	Ok(views::farm_publication(
		&user,
		id,
		&row.get::<String, _>("name"),
		row.get::<Option<String>, _>("publication_origin").is_some(),
		row.get("version"),
	)
	.into_response())
}
#[derive(Deserialize)]
struct FarmPublicationForm {
	#[serde(default)]
	csrf: String,
	version: Uuid,
	#[serde(default)]
	confirmed: bool,
}
async fn enable_farm_publication(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<FarmPublicationForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("Grup adresi yayımını onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let version: Uuid =
		query_scalar("SELECT version FROM farms WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(
				StatusCode::NOT_FOUND,
				"Sunucu grubu bulunamadı.",
			))?;
	if version != form.version {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Grup değişti. Sayfayı yenileyin.",
		));
	}
	query("UPDATE farms SET publication_origin=$3,version=$4 WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(&state.origin)
		.bind(Uuid::new_v4())
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Grup adresi yayımı etkinleştirildi",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to("/farms").into_response())
}
async fn published_farm_token(
	State(state): State<WebState>,
	Path((tenant, farm, seed)): Path<(Uuid, Uuid, Uuid)>,
) -> Result<Response, PanelError> {
	let mut tx = state.store.begin(tenant).await?;
	let seed_bytes:Vec<u8>=query_scalar("SELECT s.configuration FROM servers s JOIN farms f ON f.tenant_id=s.tenant_id AND f.id=s.farm_id WHERE s.tenant_id=$1 AND s.id=$2 AND s.farm_id=$3 AND f.publication_origin IS NOT NULL").bind(tenant).bind(seed).bind(farm).fetch_optional(&mut *tx).await?.ok_or(PanelError(StatusCode::NOT_FOUND,"Yayımlama kapalı."))?;
	let seed_config: serde_json::Value = serde_json::from_slice(
		&state
			.store
			.vault
			.open(&seed_bytes, &format!("{tenant}:{seed}:config"))?,
	)
	.map_err(anyhow::Error::from)?;
	let original: vpnhood_protocol::ServerToken =
		serde_json::from_value(seed_config["publicServerToken"].clone())
			.map_err(anyhow::Error::from)?;
	let target = crate::farms::publication_target(&mut tx, tenant, farm)
		.await?
		.ok_or(PanelError(
			StatusCode::SERVICE_UNAVAILABLE,
			"Uygun grup sunucusu yok.",
		))?;
	let target_bytes: Vec<u8> = query_scalar(
		"SELECT configuration FROM servers WHERE tenant_id=$1 AND id=$2 AND farm_id=$3",
	)
	.bind(tenant)
	.bind(target)
	.bind(farm)
	.fetch_one(&mut *tx)
	.await?;
	let config: serde_json::Value = serde_json::from_slice(
		&state
			.store
			.vault
			.open(&target_bytes, &format!("{tenant}:{target}:config"))?,
	)
	.map_err(anyhow::Error::from)?;
	let mut token =
		crate::farms::advertised_token(&mut tx, tenant, target, Some(farm), &config).await?;
	token.ct = Utc::now();
	let encrypted = token
		.encrypt_for(&original.sec, &crate::crypto::random::<16>())
		.map_err(anyhow::Error::msg)?;
	Ok((
		[(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
		encrypted,
	)
		.into_response())
}

async fn farm_certificates(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query("SELECT name,version,certificates FROM farms WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(
			StatusCode::NOT_FOUND,
			"Sunucu grubu bulunamadı.",
		))?;
	let shared: serde_json::Value = match row.get::<Option<Vec<u8>>, _>("certificates") {
		Some(bytes) => serde_json::from_slice(
			&state
				.store
				.vault
				.open(&bytes, &format!("{}:{id}:certificates", user.tenant))?,
		)
		.map_err(anyhow::Error::from)?,
		None => json!([]),
	};
	let config = json!({"certificates":shared.as_array().into_iter().flatten().map(|e|e["certificate"].clone()).collect::<Vec<_>>()});
	if user.json {
		return Ok(axum::Json(json!({"id":id,"name":row.get::<String,_>("name"),"base_code":row.get::<Uuid,_>("version"),"certificates":crate::certificates::describe(&config)})).into_response());
	}
	Ok(views::farm_certificates(
		&user,
		id,
		&row.get::<String, _>("name"),
		row.get("version"),
		crate::certificates::describe(&config),
	)
	.into_response())
}
async fn upload_farm_certificate(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<CertificateForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("Grup üyelerine sertifika dağıtımını onaylayın."));
	}
	let name = management::normalize_host(&form.tls_name).map_err(|_| bad("TLS adı geçersiz."))?;
	let version = Uuid::parse_str(&form.base_code).map_err(|_| bad("Grup sürümü geçersiz."))?;
	let (certificate, hash) = tokio::task::spawn_blocking(move || {
		crate::certificates::import_pfx(&form.pfx, &form.password, &name)
	})
	.await
	.map_err(|_| bad("PFX işlenemedi."))?
	.map_err(|_| bad("PFX, parola, özel anahtar veya sertifika zamanı geçersiz."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row =
		query("SELECT version,certificates FROM farms WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(id)
			.fetch_optional(&mut *tx)
			.await?
			.ok_or(PanelError(
				StatusCode::NOT_FOUND,
				"Sunucu grubu bulunamadı.",
			))?;
	if row.get::<Uuid, _>("version") != version {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Grup değişti. Sayfayı yenileyin.",
		));
	}
	let context = format!("{}:{id}:certificates", user.tenant);
	let mut shared: serde_json::Value = match row.get::<Option<Vec<u8>>, _>("certificates") {
		Some(bytes) => serde_json::from_slice(&state.store.vault.open(&bytes, &context)?)
			.map_err(anyhow::Error::from)?,
		None => json!([]),
	};
	let entries = shared
		.as_array_mut()
		.ok_or(bad("Grup sertifikası uygulanamadı."))?;
	let dns = crate::certificates::dns_name(&certificate);
	let same = |entry: &serde_json::Value| {
		entry["certificate"]["commonName"] == certificate["commonName"]
			|| (dns.is_some() && crate::certificates::dns_name(&entry["certificate"]) == dns)
	};
	let default = form.make_default || entries.iter().any(|e| same(e) && e["default"] == true);
	entries.retain(|e| !same(e));
	if entries.len() >= 16 {
		return Err(bad("En fazla 16 sertifika yüklenebilir."));
	}
	if default {
		for entry in entries.iter_mut() {
			entry["default"] = false.into();
		}
	}
	entries.push(json!({"certificate":certificate,"hash":hash,"default":default}));
	let servers = query(
		"SELECT id,configuration FROM servers WHERE tenant_id=$1 AND farm_id=$2 ORDER BY id FOR UPDATE",
	)
	.bind(user.tenant)
	.bind(id)
	.fetch_all(&mut *tx)
	.await?;
	for row in servers {
		let server: Uuid = row.get("id");
		let context = format!("{}:{server}:config", user.tenant);
		let mut config: serde_json::Value = serde_json::from_slice(
			&state
				.store
				.vault
				.open(&row.get::<Vec<u8>, _>("configuration"), &context)?,
		)
		.map_err(anyhow::Error::from)?;
		crate::farms::apply_certificates(&mut config, &shared)
			.map_err(|_| bad("Grup sertifikası uygulanamadı."))?;
		let code = Uuid::new_v4().to_string();
		config["configCode"] = json!(code);
		query("UPDATE servers SET configuration=$3,config_code=$4 WHERE tenant_id=$1 AND id=$2")
			.bind(user.tenant)
			.bind(server)
			.bind(state.store.vault.seal(
				&serde_json::to_vec(&config).map_err(anyhow::Error::from)?,
				&context,
			)?)
			.bind(code)
			.execute(&mut *tx)
			.await?;
	}
	query("UPDATE farms SET certificates=$3,version=$4 WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.bind(state.store.vault.seal(
			&serde_json::to_vec(&shared).map_err(anyhow::Error::from)?,
			&context,
		)?)
		.bind(Uuid::new_v4())
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Grup sertifikası üyelere dağıtıldı",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!("/farms/{id}/certificates")).into_response())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn spreadsheet_formula_is_neutralized() {
		assert_eq!(csv_cell("=SUM(1,2)"), "\"'=SUM(1,2)\"");
		assert_eq!(csv_cell("a\"b"), "\"a\"\"b\"");
	}
}

#[derive(Deserialize)]
struct DestinationForm {
	#[serde(default)]
	csrf: String,
	#[serde(default)]
	version: Option<Uuid>,
	name: String,
	seed: Uuid,
	publish_url: String,
	#[serde(default)]
	enabled: bool,
	#[serde(default)]
	auto_minutes: i32,
	#[serde(default)]
	replace_settings: bool,
	#[serde(default)]
	upload_url: String,
	#[serde(default)]
	method: String,
	#[serde(default)]
	secret: String,
	#[serde(default)]
	headers: String,
	#[serde(default)]
	form_data: String,
	#[serde(default)]
	body: String,
	#[serde(default = "plain_content_type")]
	content_type: String,
	#[serde(default)]
	confirmed: bool,
}
fn plain_content_type() -> String {
	"text/plain; charset=utf-8".into()
}
async fn destination_page(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(farm): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let name: String = query_scalar("SELECT name FROM farms WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(farm)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(
			StatusCode::NOT_FOUND,
			"Sunucu grubu bulunamadı.",
		))?;
	let rows = query(
		"SELECT p.*,s.name AS seed_name FROM external_publications p JOIN servers s ON s.tenant_id=p.tenant_id AND s.id=p.seed_id WHERE p.tenant_id=$1 AND p.farm_id=$2 ORDER BY p.name,p.id",
	)
	.bind(user.tenant)
	.bind(farm)
	.fetch_all(&mut *tx)
	.await?;
	let destinations = rows
		.iter()
		.map(crate::publication::overview)
		.collect::<Vec<_>>();
	if user.json {
		return Ok(axum::Json(json!({"items":destinations})).into_response());
	}
	let servers =
		query("SELECT id,name FROM servers WHERE tenant_id=$1 AND farm_id=$2 ORDER BY name,id")
			.bind(user.tenant)
			.bind(farm)
			.fetch_all(&mut *tx)
			.await?
			.into_iter()
			.map(|r| (r.get("id"), r.get("name")))
			.collect();
	Ok(views::destinations(&user, farm, &name, destinations, servers).into_response())
}
async fn destination_edit(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Admin).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let row = query("SELECT p.*,s.name AS seed_name FROM external_publications p JOIN servers s ON s.tenant_id=p.tenant_id AND s.id=p.seed_id WHERE p.tenant_id=$1 AND p.id=$2")
		.bind(user.tenant)
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(StatusCode::NOT_FOUND, "Yayım kaydı bulunamadı."))?;
	let item = crate::publication::overview(&row);
	let servers =
		query("SELECT id,name FROM servers WHERE tenant_id=$1 AND farm_id=$2 ORDER BY name,id")
			.bind(user.tenant)
			.bind(item.farm)
			.fetch_all(&mut *tx)
			.await?
			.into_iter()
			.map(|r| (r.get("id"), r.get("name")))
			.collect();
	Ok(views::destination_edit(&user, item, servers).into_response())
}
async fn destination_create(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(farm): Path<Uuid>,
	Form(form): Form<DestinationForm>,
) -> Result<Response, PanelError> {
	destination_save(state, headers, farm, None, form).await
}
async fn destination_update(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<DestinationForm>,
) -> Result<Response, PanelError> {
	destination_save(state, headers, Uuid::nil(), Some(id), form).await
}
async fn destination_save(
	state: WebState,
	headers: HeaderMap,
	mut farm: Uuid,
	id: Option<Uuid>,
	mut form: DestinationForm,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	if !form.confirmed {
		return Err(bad("Harici yayımı onaylayın."));
	}
	let name = management::valid_name(&form.name).map_err(|_| bad("Ad geçersiz."))?;
	if !(form.auto_minutes == 0 || (5..=1440).contains(&form.auto_minutes)) {
		return Err(bad("Yayım aralığı 0 veya 5–1440 dakika olmalı."));
	}
	let normalized = crate::publication::validate_url(&form.publish_url)
		.map_err(|_| bad("Yayım adresi genel ağda HTTPS olmalı."))?;
	if form.publish_url.len() > 2048 || form.publish_url.contains("{access_token}") {
		return Err(bad("Yayım adresi geçersiz."));
	}
	form.publish_url = normalized.to_string();
	let mut tx = state.store.begin(user.tenant).await?;
	let old = if let Some(id) = id {
		let row=query("SELECT *,lease_until>now() AS busy FROM external_publications WHERE tenant_id=$1 AND id=$2 FOR UPDATE").bind(user.tenant).bind(id).fetch_optional(&mut *tx).await?.ok_or(PanelError(StatusCode::NOT_FOUND,"Yayım kaydı bulunamadı."))?;
		if form.version != Some(row.get("version")) {
			return Err(PanelError(
				StatusCode::CONFLICT,
				"Yayım kaydı değişti. Sayfayı yenileyin.",
			));
		}
		if row.get::<Option<bool>, _>("busy") == Some(true) {
			return Err(PanelError(
				StatusCode::CONFLICT,
				"Yayım çalışıyor. Tamamlanmasını bekleyin.",
			));
		}
		farm = row.get("farm_id");
		Some(row)
	} else {
		None
	};
	// A single file cannot be encrypted for two different bootstrap secrets.
	query("SELECT id FROM tenants WHERE id=$1 FOR UPDATE")
		.bind(user.tenant)
		.fetch_one(&mut *tx)
		.await?;
	let conflict:bool=query_scalar("SELECT EXISTS(SELECT FROM external_publications WHERE tenant_id=$1 AND publish_url=$2 AND seed_id<>$3 AND id<>$4)").bind(user.tenant).bind(&form.publish_url).bind(form.seed).bind(id.unwrap_or(Uuid::nil())).fetch_one(&mut *tx).await?;
	if conflict {
		return Err(bad(
			"Aynı yayım dosyası farklı başlangıç sunucuları için kullanılamaz.",
		));
	}
	// Lock the farm to serialize the per-farm destination limit and seed membership check.
	query("SELECT id FROM farms WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
		.bind(user.tenant)
		.bind(farm)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(
			StatusCode::NOT_FOUND,
			"Sunucu grubu bulunamadı.",
		))?;
	let member: bool = query_scalar(
		"SELECT EXISTS(SELECT FROM servers WHERE tenant_id=$1 AND farm_id=$2 AND id=$3)",
	)
	.bind(user.tenant)
	.bind(farm)
	.bind(form.seed)
	.fetch_one(&mut *tx)
	.await?;
	if !member {
		return Err(bad("Başlangıç sunucusu bu gruba ait olmalı."));
	}
	if old.is_none() {
		let count: i64 = query_scalar(
			"SELECT count(*) FROM external_publications WHERE tenant_id=$1 AND farm_id=$2",
		)
		.bind(user.tenant)
		.bind(farm)
		.fetch_one(&mut *tx)
		.await?;
		if count >= 16 {
			return Err(bad("Bir grupta en fazla 16 yayım kaydı olabilir."));
		}
	}
	let destination = id.unwrap_or_else(Uuid::new_v4);
	let specification = match &old {
		Some(row) if !form.replace_settings => row.get("specification"),
		_ => {
			let spec = crate::publication::Specification {
				upload_url: form.upload_url,
				method: form.method,
				secret: form.secret,
				headers: form.headers,
				form_data: form.form_data,
				body: form.body,
				content_type: form.content_type,
			};
			spec.validate().map_err(|_|bad("Yükleme ayarları geçersiz. HTTPS adresini, yöntemi ve şablonları kontrol edin; Body ve Form-Data birlikte kullanılamaz."))?;
			state.store.vault.seal(
				&serde_json::to_vec(&spec).map_err(anyhow::Error::from)?,
				&format!("{}:{destination}:publisher", user.tenant),
			)?
		}
	};
	// Successful publication must be repeated when public URL/seed/templates change.
	let changed = old.as_ref().is_none_or(|r| {
		form.replace_settings
			|| r.get::<String, _>("publish_url") != form.publish_url
			|| r.get::<Uuid, _>("seed_id") != form.seed
	});
	let status = if form.enabled { "Queued" } else { "Disabled" };
	query("INSERT INTO external_publications(tenant_id,id,farm_id,seed_id,name,publish_url,specification,enabled,auto_minutes,status,next_due) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,CASE WHEN $8 THEN now() ELSE NULL END) ON CONFLICT(tenant_id,id) DO UPDATE SET seed_id=$4,name=$5,publish_url=$6,specification=$7,enabled=$8,auto_minutes=$9,status=$10,next_due=CASE WHEN $8 THEN now() ELSE NULL END,version=gen_random_uuid(),lease_until=NULL,message='',last_success=CASE WHEN $11 THEN NULL ELSE external_publications.last_success END").bind(user.tenant).bind(destination).bind(farm).bind(form.seed).bind(name).bind(form.publish_url).bind(specification).bind(form.enabled).bind(form.auto_minutes).bind(status).bind(changed).execute(&mut *tx).await?;
	auth::audit(
		&mut tx,
		&user,
		"Harici yayım ayarları kaydedildi",
		&destination.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!("/farms/{farm}/destinations")).into_response())
}
#[derive(Deserialize)]
struct PushPublicationForm {
	#[serde(default)]
	csrf: String,
	version: Uuid,
	#[serde(default)]
	confirmed: bool,
}
async fn destination_push(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<PushPublicationForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("Harici yayımı onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let row=query("SELECT version,enabled,lease_until>now() AS busy,farm_id FROM external_publications WHERE tenant_id=$1 AND id=$2 FOR UPDATE").bind(user.tenant).bind(id).fetch_optional(&mut *tx).await?.ok_or(PanelError(StatusCode::NOT_FOUND,"Yayım kaydı bulunamadı."))?;
	if row.get::<Uuid, _>("version") != form.version {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Yayım kaydı değişti. Sayfayı yenileyin.",
		));
	}
	if !row.get::<bool, _>("enabled") || row.get::<Option<bool>, _>("busy") == Some(true) {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Yayım kapalı veya çalışıyor.",
		));
	}
	query(
		"UPDATE external_publications SET next_due=now(),status='Queued' WHERE tenant_id=$1 AND id=$2",
	)
	.bind(user.tenant)
	.bind(id)
	.execute(&mut *tx)
	.await?;
	auth::audit(
		&mut tx,
		&user,
		"Harici yayım sıraya alındı",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!(
		"/farms/{}/destinations",
		row.get::<Uuid, _>("farm_id")
	))
	.into_response())
}
async fn destinations_push_all(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(farm): Path<Uuid>,
	Form(form): Form<ConfirmForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
	if !form.confirmed {
		return Err(bad("Harici yayımı onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	query("SELECT id FROM farms WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(farm)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(
			StatusCode::NOT_FOUND,
			"Sunucu grubu bulunamadı.",
		))?;
	query("UPDATE external_publications SET next_due=now(),status='Queued' WHERE tenant_id=$1 AND farm_id=$2 AND enabled AND (lease_until IS NULL OR lease_until<now())").bind(user.tenant).bind(farm).execute(&mut *tx).await?;
	auth::audit(
		&mut tx,
		&user,
		"Grup harici yayımları sıraya alındı",
		&farm.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!("/farms/{farm}/destinations")).into_response())
}
json_read!(api_destinations, Uuid, destination_page);
json_write!(
	api_destination_create,
	Uuid,
	DestinationForm,
	destination_create
);
json_write!(
	api_destination_update,
	Uuid,
	DestinationForm,
	destination_update
);
json_write!(
	api_destination_push,
	Uuid,
	PushPublicationForm,
	destination_push
);
json_write!(
	api_destinations_push_all,
	Uuid,
	ConfirmForm,
	destinations_push_all
);

async fn destination_remove(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	Form(form): Form<PushPublicationForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	if !form.confirmed {
		return Err(bad("Harici yayımı onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	let row=query("SELECT version,lease_until>now() AS busy,farm_id FROM external_publications WHERE tenant_id=$1 AND id=$2 FOR UPDATE").bind(user.tenant).bind(id).fetch_optional(&mut *tx).await?.ok_or(PanelError(StatusCode::NOT_FOUND,"Yayım kaydı bulunamadı."))?;
	if row.get::<Uuid, _>("version") != form.version
		|| row.get::<Option<bool>, _>("busy") == Some(true)
	{
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Yayım kaydı değişti veya çalışıyor.",
		));
	}
	query("DELETE FROM external_publications WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(id)
		.execute(&mut *tx)
		.await?;
	auth::audit(
		&mut tx,
		&user,
		"Harici yayım hedefi kaldırıldı",
		&id.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!(
		"/farms/{}/destinations",
		row.get::<Uuid, _>("farm_id")
	))
	.into_response())
}
json_write!(
	api_destination_remove,
	Uuid,
	PushPublicationForm,
	destination_remove
);

json_read!(api_autosign, Uuid, autosign);
json_write!(api_save_autosign, Uuid, AutoSignForm, save_autosign);
#[derive(Deserialize)]
struct AutoSignForm {
	#[serde(default)]
	csrf: String,
	version: Option<Uuid>,
	domain: String,
	email: String,
	#[serde(default)]
	staging: bool,
	#[serde(default)]
	enabled: bool,
	#[serde(default)]
	confirmed: bool,
	#[serde(default)]
	agree_tos: bool,
}
async fn autosign(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(server): Path<Uuid>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, None, Permission::Read).await?;
	let mut tx = state.store.begin(user.tenant).await?;
	let name: String = query_scalar("SELECT name FROM servers WHERE tenant_id=$1 AND id=$2")
		.bind(user.tenant)
		.bind(server)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."))?;
	let data:Option<serde_json::Value>=query_scalar("SELECT jsonb_build_object('id',id,'version',version,'domain',domain,'email',email,'staging',staging,'enabled',enabled,'status',status,'message',message,'last_attempt',last_attempt,'last_success',last_success,'expires_at',expires_at,'next_due',next_due) FROM acme_orders WHERE tenant_id=$1 AND server_id=$2").bind(user.tenant).bind(server).fetch_optional(&mut *tx).await?;
	if user.json {
		return Ok(axum::Json(json!({"server":server,"order":data})).into_response());
	}
	Ok(views::autosign(&user, server, &name, data).into_response())
}
async fn save_autosign(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(server): Path<Uuid>,
	Form(form): Form<AutoSignForm>,
) -> Result<Response, PanelError> {
	let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
	if !form.confirmed || (form.enabled && !form.agree_tos) {
		return Err(bad("AutoSign etkilerini ve CA koşullarını onaylayın."));
	}
	let domain = form.domain.trim().to_ascii_lowercase();
	let email = form.email.trim();
	crate::acme::validate(&domain, email).map_err(|_| bad("Alan adı veya e-posta geçersiz."))?;
	let mut tx = state.store.begin(user.tenant).await?;
	// Serialize first creation and changes with server row. Worker always locks job before server;
	// reject busy job before taking the server lock to avoid that inversion.
	let busy:bool=query_scalar("SELECT EXISTS(SELECT FROM acme_orders WHERE tenant_id=$1 AND server_id=$2 AND lease_until>now())").bind(user.tenant).bind(server).fetch_one(&mut *tx).await?;
	if busy {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Sertifika işi çalışıyor. Tamamlanmasını bekleyin.",
		));
	}
	let existing=query("SELECT id,version,lease_until>now() AS busy,last_attempt>now()-interval '5 minutes' AS recent FROM acme_orders WHERE tenant_id=$1 AND server_id=$2 FOR UPDATE").bind(user.tenant).bind(server).fetch_optional(&mut *tx).await?;
	if let Some(row) = &existing {
		if row.get::<Option<bool>, _>("busy") == Some(true) {
			return Err(PanelError(
				StatusCode::CONFLICT,
				"Sertifika işi çalışıyor. Tamamlanmasını bekleyin.",
			));
		}
		if form.version != Some(row.get("version")) {
			return Err(PanelError(
				StatusCode::CONFLICT,
				"Ayarlar başka bir işlemle değişmiş. Sayfayı yenileyin.",
			));
		}
		if form.enabled && row.get::<Option<bool>, _>("recent") == Some(true) {
			return Err(bad("Yeni sertifika denemesi için beş dakika bekleyin."));
		}
	} else if form.version.is_some() {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Ayarlar başka bir işlemle değişmiş. Sayfayı yenileyin.",
		));
	}
	let owned: Option<Uuid> =
		query_scalar("SELECT id FROM servers WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
			.bind(user.tenant)
			.bind(server)
			.fetch_optional(&mut *tx)
			.await?;
	if owned.is_none() {
		return Err(PanelError(StatusCode::NOT_FOUND, "Sunucu bulunamadı."));
	}
	let id = existing
		.map(|r| r.get::<Uuid, _>("id"))
		.unwrap_or_else(Uuid::new_v4);
	let result=query("INSERT INTO acme_orders(tenant_id,id,server_id,domain,email,staging,enabled,next_due,status,version) VALUES($1,$2,$3,$4,$5,$6,$7,CASE WHEN $7 THEN now() END,$8,$9) ON CONFLICT(tenant_id,server_id) DO UPDATE SET domain=$4,email=$5,staging=$6,enabled=$7,next_due=CASE WHEN $7 THEN now() END,status=$8,version=$9,last_success=CASE WHEN acme_orders.domain=$4 AND acme_orders.staging=$6 AND acme_orders.email=$5 THEN acme_orders.last_success END,expires_at=CASE WHEN acme_orders.domain=$4 AND acme_orders.staging=$6 AND acme_orders.email=$5 THEN acme_orders.expires_at END,message='' WHERE acme_orders.version=$10 AND (acme_orders.lease_until IS NULL OR acme_orders.lease_until<now())").bind(user.tenant).bind(id).bind(server).bind(domain).bind(email).bind(form.staging).bind(form.enabled).bind(if form.enabled{"Queued"}else{"Disabled"}).bind(Uuid::new_v4()).bind(form.version).execute(&mut *tx).await?;
	if result.rows_affected() != 1 {
		return Err(PanelError(
			StatusCode::CONFLICT,
			"Ayarlar başka bir işlemle değişmiş. Sayfayı yenileyin.",
		));
	}
	auth::audit(
		&mut tx,
		&user,
		"AutoSign ayarı değiştirildi",
		&server.to_string(),
	)
	.await?;
	tx.commit().await?;
	Ok(Redirect::to(&format!("/servers/{server}/autosign")).into_response())
}

async fn api_login_form() -> Response {
	let csrf = auth::nonce();
	(
		[(
			header::SET_COOKIE,
			auth::cookie_header(auth::LOGIN_COOKIE, &csrf, 600),
		)],
		axum::Json(json!({"csrf":csrf})),
	)
		.into_response()
}
async fn api_login(
	State(state): State<WebState>,
	headers: HeaderMap,
	axum::Json(form): axum::Json<LoginForm>,
) -> Response {
	api_result(login(State(state), headers, Form(form)).await)
}
async fn api_me(State(state): State<WebState>, headers: HeaderMap) -> Response {
	api_result(async {
		let user=require(&state,&headers,None,Permission::Read).await?;
		Ok(axum::Json(json!({"id":user.id,"tenant":user.tenant,"email":user.email,"role":user.role,"csrf":user.csrf,"bot":user.bot,"tenant_name":user.tenant_name})).into_response())
	}.await)
}

#[path = "web_removal.rs"]
mod removal;

#[path = "web_account_security.rs"]
mod account_security;
