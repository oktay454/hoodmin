//! Human account factors. No challenge state or TOTP secret is trusted from the browser.
use super::*;
use webauthn_rs::prelude::*;

type Tx<'a> = sqlx_core::transaction::Transaction<'a, sqlx_postgres::Postgres>;

#[derive(Deserialize)]
pub(super) struct FactorForm {
	#[serde(default)]
	csrf: String,
	#[serde(default)]
	password: String,
	#[serde(default)]
	code: String,
	#[serde(default)]
	name: String,
	#[serde(default)]
	confirmed: bool,
}
#[derive(Deserialize)]
pub(super) struct PasskeyStart {
	csrf: String,
	email: String,
}
#[derive(Deserialize)]
pub(super) struct PasskeyFinish {
	csrf: String,
	challenge_id: Uuid,
	credential: serde_json::Value,
}
fn invalid() -> PanelError {
	bad("Doğrulama başarısız. Bilgileri kontrol edip yeniden deneyin.")
}
fn binding(value: &str) -> Vec<u8> {
	Sha256::digest(value.as_bytes()).to_vec()
}
fn totp(secret: &[u8]) -> Result<totp_rs::Totp, PanelError> {
	totp_rs::Builder::new()
		.with_secret(secret.to_vec())
		.build()
		.map_err(|_| invalid())
}
fn now() -> Result<u64, PanelError> {
	u64::try_from(Utc::now().timestamp()).map_err(|_| invalid())
}

pub(super) async fn rate(state: &WebState, key: &str, max: i32) -> Result<(), PanelError> {
	let count:i32=query_scalar("INSERT INTO login_attempts(key,failures,window_start) VALUES($1,1,now()) ON CONFLICT(key) DO UPDATE SET failures=CASE WHEN login_attempts.window_start<now()-interval '10 minutes' THEN 1 ELSE login_attempts.failures+1 END,window_start=CASE WHEN login_attempts.window_start<now()-interval '10 minutes' THEN now() ELSE login_attempts.window_start END RETURNING failures")
		.bind(binding(key)).fetch_one(&state.store.pool).await?;
	if count > max {
		return Err(PanelError(
			StatusCode::TOO_MANY_REQUESTS,
			"Çok sayıda giriş denemesi. 10 dakika sonra yeniden deneyin.",
		));
	}
	Ok(())
}

pub(super) async fn verify_second(
	state: &WebState,
	tx: &mut Tx<'_>,
	account: Uuid,
	code: &str,
) -> Result<bool, PanelError> {
	let row=query("SELECT totp_secret,last_step,recovery_hashes FROM account_security WHERE account_id=$1 FOR UPDATE").bind(account).fetch_optional(&mut **tx).await?;
	let Some(row) = row else { return Ok(true) };
	let Some(secret) = row.get::<Option<Vec<u8>>, _>("totp_secret") else {
		return Ok(true);
	};
	if code.len() > 128 || code.is_empty() {
		return Ok(false);
	}
	let raw = state
		.store
		.vault
		.open(&secret, &format!("{account}:totp"))?;
	if let Some(step) = totp(&raw)?.check(code, now()?) {
		let step = step as i64;
		if row
			.get::<Option<i64>, _>("last_step")
			.is_none_or(|last| step > last)
		{
			query("UPDATE account_security SET last_step=$2 WHERE account_id=$1")
				.bind(account)
				.bind(step)
				.execute(&mut **tx)
				.await?;
			return Ok(true);
		}
	}
	let candidate =
		base64::engine::general_purpose::STANDARD.encode(Sha256::digest(code.trim().as_bytes()));
	let hashes: serde_json::Value = row.get("recovery_hashes");
	let mut values: Vec<String> = serde_json::from_value(hashes).map_err(|_| invalid())?;
	if let Some(index) = values
		.iter()
		.position(|hash| auth::same_token(hash, &candidate))
	{
		values.remove(index);
		query("UPDATE account_security SET recovery_hashes=$2 WHERE account_id=$1")
			.bind(account)
			.bind(json!(values))
			.execute(&mut **tx)
			.await?;
		return Ok(true);
	}
	Ok(false)
}

async fn human(
	state: &WebState,
	headers: &HeaderMap,
	csrf: Option<&str>,
) -> Result<User, PanelError> {
	let user = require(state, headers, csrf, Permission::Read).await?;
	if user.bot {
		return Err(PanelError(
			StatusCode::FORBIDDEN,
			"Bu işlem insan hesabı oturumu gerektirir.",
		));
	}
	Ok(user)
}
async fn reauthenticate(
	state: &WebState,
	user: &User,
	form: &FactorForm,
) -> Result<Uuid, PanelError> {
	rate(state, &format!("security:{}", user.id), 20).await?;
	let account = query("SELECT password_hash,auth_version FROM accounts WHERE id=$1 AND active")
		.bind(user.id)
		.fetch_one(&state.store.pool)
		.await?;
	if !auth::verify_password(form.password.clone(), account.get("password_hash")).await {
		return Err(invalid());
	}
	let mut tx = state.store.begin(user.tenant).await?;
	if !verify_second(state, &mut tx, user.id, &form.code).await? {
		return Err(invalid());
	}
	tx.commit().await?;
	Ok(account.get("auth_version"))
}
async fn changed(tx: &mut Tx<'_>, user: &User, action: &str) -> Result<(), PanelError> {
	query("UPDATE accounts SET auth_version=gen_random_uuid() WHERE id=$1")
		.bind(user.id)
		.execute(&mut **tx)
		.await?;
	query("DELETE FROM auth_challenges WHERE account_id=$1")
		.bind(user.id)
		.execute(&mut **tx)
		.await?;
	query("DELETE FROM web_sessions WHERE account_id=$1 AND csrf<>$2")
		.bind(user.id)
		.bind(&user.csrf)
		.execute(&mut **tx)
		.await?;
	auth::audit(tx, user, action, "account-security").await?;
	Ok(())
}
fn recovery() -> (Vec<String>, serde_json::Value) {
	let values: Vec<String> = (0..10)
		.map(|_| URL_SAFE_NO_PAD.encode(crate::crypto::random::<16>()))
		.collect();
	let hashes: Vec<String> = values
		.iter()
		.map(|s| base64::engine::general_purpose::STANDARD.encode(Sha256::digest(s.as_bytes())))
		.collect();
	(values, json!(hashes))
}

pub(super) async fn status(State(state): State<WebState>, headers: HeaderMap) -> Response {
	api_result(async {
		let user=human(&state,&headers,None).await?;
		let row=query("SELECT totp_secret IS NOT NULL AS enabled,jsonb_array_length(recovery_hashes) AS remaining FROM account_security WHERE account_id=$1").bind(user.id).fetch_optional(&state.store.pool).await?;
		let keys=query("SELECT id,name,created_at FROM account_passkeys WHERE account_id=$1 ORDER BY created_at,id").bind(user.id).fetch_all(&state.store.pool).await?.into_iter().map(|row|json!({"id":row.get::<Uuid,_>("id"),"name":row.get::<String,_>("name"),"created_at":row.get::<DateTime<Utc>,_>("created_at")})).collect::<Vec<_>>();
		Ok(axum::Json(json!({"totp_enabled":row.as_ref().is_some_and(|r|r.get::<bool,_>("enabled")),"recovery_remaining":row.map(|r|r.get::<i32,_>("remaining")).unwrap_or(0),"passkeys":keys})).into_response())
	}.await)
}
pub(super) async fn factor(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(action): Path<String>,
	axum::Json(form): axum::Json<FactorForm>,
) -> Response {
	api_result(async {
		let user=human(&state,&headers,Some(&form.csrf)).await?;
		if !matches!(action.as_str(),"setup"|"enable"|"disable"|"recovery"|"cancel") {return Err(PanelError(StatusCode::NOT_FOUND,"API kaynağı bulunamadı."))}
		let version=if action=="enable" {rate(&state,&format!("security:{}",user.id),20).await?; None} else {Some(reauthenticate(&state,&user,&form).await?)};
		let mut tx=state.store.begin(user.tenant).await?;
		let current:Uuid=query_scalar("SELECT auth_version FROM accounts WHERE id=$1 AND active FOR UPDATE").bind(user.id).fetch_one(&mut *tx).await?;
		if version.is_some_and(|v|v!=current) {return Err(invalid())}
		query("INSERT INTO account_security(account_id) VALUES($1) ON CONFLICT DO NOTHING").bind(user.id).execute(&mut *tx).await?;
		let row=query("SELECT * FROM account_security WHERE account_id=$1 FOR UPDATE").bind(user.id).fetch_one(&mut *tx).await?;
		let enabled=row.get::<Option<Vec<u8>>,_>("totp_secret").is_some();
		let response=match action.as_str() {
			"setup"=>{
				if enabled {return Err(bad("TOTP zaten etkin. Önce devre dışı bırakın."))}
				let secret=crate::crypto::random::<20>();
				let encoded=totp_rs::Secret::from(secret.to_vec()).to_base32();
				let mut url=url::Url::parse("otpauth://totp/").map_err(|_|invalid())?;
				url.set_path(&format!("Hoodmin:{}",user.email));
				url.query_pairs_mut().append_pair("secret",&encoded).append_pair("issuer","Hoodmin").append_pair("algorithm","SHA1").append_pair("digits","6").append_pair("period","30");
				let qr=qrcode::QrCode::new(url.as_str()).map_err(|_|invalid())?.render::<qrcode::render::svg::Color>().min_dimensions(240,240).build();
				query("UPDATE account_security SET pending_secret=$2,pending_binding=$3,pending_until=now()+interval '5 minutes' WHERE account_id=$1").bind(user.id).bind(state.store.vault.seal(&secret,&format!("{}:totp-pending",user.id))?).bind(binding(&user.csrf)).execute(&mut *tx).await?;
				json!({"secret":encoded,"uri":url.as_str(),"qr_svg":qr})
			}
			"enable"=>{
				if enabled || row.get::<Option<DateTime<Utc>>,_>("pending_until").is_none_or(|time|time<=Utc::now()) || row.get::<Option<Vec<u8>>,_>("pending_binding").as_deref()!=Some(binding(&user.csrf).as_slice()) {return Err(invalid())}
				let secret=state.store.vault.open(&row.get::<Option<Vec<u8>>,_>("pending_secret").ok_or_else(invalid)?,&format!("{}:totp-pending",user.id))?;
				let step=totp(&secret)?.check(&form.code,now()?).ok_or_else(invalid)? as i64;
				let (codes,hashes)=recovery();
				query("UPDATE account_security SET totp_secret=$2,last_step=$3,recovery_hashes=$4,pending_secret=NULL,pending_binding=NULL,pending_until=NULL WHERE account_id=$1").bind(user.id).bind(state.store.vault.seal(&secret,&format!("{}:totp",user.id))?).bind(step).bind(hashes).execute(&mut *tx).await?;
				changed(&mut tx,&user,"TOTP etkinleştirildi").await?;
				json!({"recovery_codes":codes})
			}
			"cancel"=>{
				query("UPDATE account_security SET pending_secret=NULL,pending_binding=NULL,pending_until=NULL WHERE account_id=$1").bind(user.id).execute(&mut *tx).await?;
				json!({"ok":true})
			}
			"disable"=>{
				if !form.confirmed {return Err(bad("TOTP kapatmayı onaylayın."))}
				query("DELETE FROM account_security WHERE account_id=$1").bind(user.id).execute(&mut *tx).await?;
				changed(&mut tx,&user,"TOTP devre dışı bırakıldı").await?;
				json!({"ok":true})
			}
			"recovery"=>{
				if !enabled || !form.confirmed {return Err(invalid())}
				let (codes,hashes)=recovery();
				query("UPDATE account_security SET recovery_hashes=$2 WHERE account_id=$1").bind(user.id).bind(hashes).execute(&mut *tx).await?;
				changed(&mut tx,&user,"Kurtarma kodları yenilendi").await?;
				json!({"recovery_codes":codes})
			}
			_=>unreachable!(),
		};
		tx.commit().await?;
		Ok(axum::Json(response).into_response())
	}.await)
}

fn webauthn(state: &WebState) -> Result<Webauthn, PanelError> {
	let origin = url::Url::parse(&state.origin).map_err(|_| invalid())?;
	WebauthnBuilder::new(origin.host_str().ok_or_else(invalid)?, &origin)
		.map_err(|_| invalid())?
		.rp_name("Hoodmin")
		.build()
		.map_err(|_| invalid())
}
fn login_csrf(state: &WebState, headers: &HeaderMap, csrf: &str) -> Result<Vec<u8>, PanelError> {
	check_origin(state, headers)?;
	let cookie = auth::cookie(headers, auth::LOGIN_COOKIE).ok_or_else(invalid)?;
	if !auth::same_token(&cookie, csrf) {
		return Err(invalid());
	}
	Ok(binding(&cookie))
}
async fn keys(state: &WebState, account: Uuid) -> Result<Vec<Passkey>, PanelError> {
	let rows =
		query("SELECT credential FROM account_passkeys WHERE account_id=$1 ORDER BY id LIMIT 20")
			.bind(account)
			.fetch_all(&state.store.pool)
			.await?;
	rows.into_iter()
		.map(|r| serde_json::from_value(r.get("credential")).map_err(|_| invalid()))
		.collect()
}
async fn challenge(
	state: &WebState,
	account: Uuid,
	version: Uuid,
	kind: &str,
	binding: Vec<u8>,
	data: serde_json::Value,
) -> Result<Uuid, PanelError> {
	let mut tx = state.store.begin(Uuid::nil()).await?;
	query("SELECT id FROM accounts WHERE id=$1 AND active AND auth_version=$2 FOR UPDATE")
		.bind(account)
		.bind(version)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or_else(invalid)?;
	query("DELETE FROM auth_challenges WHERE expires_at<=now() OR (account_id=$1 AND kind=$2 AND binding=$3)").bind(account).bind(kind).bind(&binding).execute(&mut *tx).await?;
	let count: i64 = query_scalar("SELECT count(*) FROM auth_challenges WHERE account_id=$1")
		.bind(account)
		.fetch_one(&mut *tx)
		.await?;
	if count >= 10 {
		return Err(bad(
			"Çok sayıda bekleyen doğrulama var. Birkaç dakika sonra yeniden deneyin.",
		));
	}
	let id = Uuid::new_v4();
	query("INSERT INTO auth_challenges(id,account_id,kind,binding,state,auth_version) SELECT $1,id,$2,$3,$4,auth_version FROM accounts WHERE id=$5 AND active").bind(id).bind(kind).bind(binding).bind(data).bind(account).execute(&mut *tx).await?;
	tx.commit().await?;
	Ok(id)
}
async fn consume(
	state: &WebState,
	id: Uuid,
	kind: &str,
	binding: Vec<u8>,
) -> Result<sqlx_postgres::PgRow, PanelError> {
	// Burn the one-time challenge before crypto verification, including failed assertions.
	query("DELETE FROM auth_challenges WHERE id=$1 AND kind=$2 AND binding=$3 AND expires_at>now() RETURNING account_id,state,auth_version").bind(id).bind(kind).bind(binding).fetch_optional(&state.store.pool).await?.ok_or_else(invalid)
}
pub(super) async fn registration_start(
	State(state): State<WebState>,
	headers: HeaderMap,
	axum::Json(form): axum::Json<FactorForm>,
) -> Response {
	api_result(
		async {
			let user = human(&state, &headers, Some(&form.csrf)).await?;
			let version = reauthenticate(&state, &user, &form).await?;
			let name = management::valid_name(&form.name)
				.map_err(|_| bad("Geçiş anahtarı adı geçersiz."))?;
			let keys = keys(&state, user.id).await?;
			if keys.len() >= 10 {
				return Err(bad("En fazla 10 geçiş anahtarı eklenebilir."));
			}
			let (options, registration) = webauthn(&state)?
				.start_passkey_registration(
					user.id,
					&user.email,
					&user.email,
					Some(keys.iter().map(|k| k.cred_id().clone()).collect()),
				)
				.map_err(|_| invalid())?;
			let id = challenge(
				&state,
				user.id,
				version,
				"registration",
				binding(&user.csrf),
				json!({"registration":registration,"name":name}),
			)
			.await?;
			Ok(axum::Json(json!({"challenge_id":id,"options":options})).into_response())
		}
		.await,
	)
}
pub(super) async fn registration_finish(
	State(state): State<WebState>,
	headers: HeaderMap,
	axum::Json(form): axum::Json<PasskeyFinish>,
) -> Response {
	api_result(async {
		let user=human(&state,&headers,Some(&form.csrf)).await?;
		let row=consume(&state,form.challenge_id,"registration",binding(&user.csrf)).await?;
		if row.get::<Uuid,_>("account_id")!=user.id {return Err(invalid())}
		let data:serde_json::Value=row.get("state");
		let registration:PasskeyRegistration=serde_json::from_value(data["registration"].clone()).map_err(|_|invalid())?;
		let credential:RegisterPublicKeyCredential=serde_json::from_value(form.credential).map_err(|_|invalid())?;
		let key=webauthn(&state)?.finish_passkey_registration(&credential,&registration).map_err(|_|invalid())?;
		let mut tx=state.store.begin(user.tenant).await?;
		query("SELECT id FROM accounts WHERE id=$1 AND auth_version=$2 AND active FOR UPDATE").bind(user.id).bind(row.get::<Uuid,_>("auth_version")).fetch_optional(&mut *tx).await?.ok_or_else(invalid)?;
		let count:i64=query_scalar("SELECT count(*) FROM account_passkeys WHERE account_id=$1").bind(user.id).fetch_one(&mut *tx).await?;
		if count>=10 {return Err(bad("En fazla 10 geçiş anahtarı eklenebilir."))}
		query("INSERT INTO account_passkeys(id,account_id,name,credential_id,credential) VALUES($1,$2,$3,$4,$5)").bind(Uuid::new_v4()).bind(user.id).bind(data["name"].as_str().ok_or_else(invalid)?).bind(key.cred_id().as_slice()).bind(json!(key)).execute(&mut *tx).await?;
		changed(&mut tx,&user,"Geçiş anahtarı eklendi").await?;
		tx.commit().await?;
		Ok(axum::Json(json!({"ok":true})).into_response())
	}.await)
}
pub(super) async fn authentication_start(
	State(state): State<WebState>,
	headers: HeaderMap,
	axum::Json(form): axum::Json<PasskeyStart>,
) -> Response {
	api_result(
		async {
			let binding = login_csrf(&state, &headers, &form.csrf)?;
			let email = auth::email(&form.email).map_err(|_| invalid())?;
			let peer = headers
				.get("x-real-ip")
				.and_then(|s| s.to_str().ok())
				.unwrap_or("local");
			rate(&state, &format!("passkey-ip:{peer}"), 100).await?;
			rate(&state, &format!("passkey-email:{email}"), 20).await?;
			let account = query("SELECT id,auth_version FROM accounts WHERE email=$1 AND active")
				.bind(email)
				.fetch_optional(&state.store.pool)
				.await?
				.ok_or_else(invalid)?;
			let id: Uuid = account.get("id");
			let credentials = keys(&state, id).await?;
			if credentials.is_empty() {
				return Err(invalid());
			}
			let (options, authentication) = webauthn(&state)?
				.start_passkey_authentication(&credentials)
				.map_err(|_| invalid())?;
			let challenge_id = challenge(
				&state,
				id,
				account.get("auth_version"),
				"authentication",
				binding,
				json!(authentication),
			)
			.await?;
			Ok(axum::Json(json!({"challenge_id":challenge_id,"options":options})).into_response())
		}
		.await,
	)
}
pub(super) async fn authentication_finish(
	State(state): State<WebState>,
	headers: HeaderMap,
	axum::Json(form): axum::Json<PasskeyFinish>,
) -> Response {
	api_result(async {
		let binding=login_csrf(&state,&headers,&form.csrf)?;
		let row=consume(&state,form.challenge_id,"authentication",binding).await?;
		let account:Uuid=row.get("account_id");
		let authentication:PasskeyAuthentication=serde_json::from_value(row.get("state")).map_err(|_|invalid())?;
		let credential:PublicKeyCredential=serde_json::from_value(form.credential).map_err(|_|invalid())?;
		let result=webauthn(&state)?.finish_passkey_authentication(&credential,&authentication).map_err(|_|invalid())?;
		if !result.user_verified() {return Err(invalid())}
		let mut tx=state.store.begin(Uuid::nil()).await?;
		let stored=query("SELECT id,credential FROM account_passkeys WHERE account_id=$1 AND credential_id=$2 FOR UPDATE").bind(account).bind(result.cred_id().as_slice()).fetch_optional(&mut *tx).await?.ok_or_else(invalid)?;
		let mut key:Passkey=serde_json::from_value(stored.get("credential")).map_err(|_|invalid())?;
		key.update_credential(&result).ok_or_else(invalid)?;
		query("UPDATE account_passkeys SET credential=$2 WHERE id=$1").bind(stored.get::<Uuid,_>("id")).bind(json!(key)).execute(&mut *tx).await?;
		let identity=query("SELECT email,default_tenant_id FROM accounts WHERE id=$1 AND active AND auth_version=$2").bind(account).bind(row.get::<Uuid,_>("auth_version")).fetch_optional(&mut *tx).await?.ok_or_else(invalid)?;
		tx.commit().await?;
		finish_login(&state,account,identity.get("email"),identity.get("default_tenant_id"),row.get("auth_version")).await
	}.await)
}
pub(super) async fn passkey_remove(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	axum::Json(form): axum::Json<FactorForm>,
) -> Response {
	api_result(
		async {
			let user = human(&state, &headers, Some(&form.csrf)).await?;
			if !form.confirmed {
				return Err(bad("Kalıcı silme işlemini onaylayın."));
			}
			let version = reauthenticate(&state, &user, &form).await?;
			let mut tx = state.store.begin(user.tenant).await?;
			query("SELECT id FROM accounts WHERE id=$1 AND active AND auth_version=$2 FOR UPDATE")
				.bind(user.id)
				.bind(version)
				.fetch_optional(&mut *tx)
				.await?
				.ok_or_else(invalid)?;
			query("DELETE FROM account_passkeys WHERE id=$1 AND account_id=$2 RETURNING id")
				.bind(id)
				.bind(user.id)
				.fetch_optional(&mut *tx)
				.await?
				.ok_or(PanelError(StatusCode::NOT_FOUND, "Kayıt bulunamadı."))?;
			changed(&mut tx, &user, "Geçiş anahtarı silindi").await?;
			tx.commit().await?;
			Ok(axum::Json(json!({"ok":true})).into_response())
		}
		.await,
	)
}
