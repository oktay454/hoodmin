//! Explicit, tenant-scoped removal. Related records are retained or removed deliberately.
use super::*;

pub(super) async fn integration(
	State(state): State<WebState>,
	headers: HeaderMap,
	axum::Json(form): axum::Json<ConfirmForm>,
) -> Response {
	api_result(
		async {
			api_preflight(&state, &headers).await?;
			let user = require(&state, &headers, Some(&form.csrf), Permission::Admin).await?;
			if !form.confirmed {
				return Err(bad("Kalıcı silme işlemini onaylayın."));
			}
			let mut tx = state.store.begin(user.tenant).await?;
			query("DELETE FROM ad_hooks WHERE tenant_id=$1")
				.bind(user.tenant)
				.execute(&mut *tx)
				.await?;
			auth::audit(
				&mut tx,
				&user,
				"Ödüllü reklam entegrasyonu kaldırıldı",
				"ad-hook",
			)
			.await?;
			tx.commit().await?;
			Ok(axum::Json(json!({"ok":true})).into_response())
		}
		.await,
	)
}

#[derive(Deserialize)]
pub(super) struct CertificateRemoval {
	csrf: String,
	base_code: String,
	name: String,
	fingerprint: String,
	#[serde(default)]
	confirmed: bool,
}
pub(super) async fn certificate(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path((resource, id)): Path<(String, Uuid)>,
	axum::Json(form): axum::Json<CertificateRemoval>,
) -> Response {
	api_result(
		async {
			api_preflight(&state, &headers).await?;
			let user = require(&state, &headers, Some(&form.csrf), Permission::Write).await?;
			if !form.confirmed {
				return Err(bad("Kalıcı silme işlemini onaylayın."));
			}
			let mut tx = state.store.begin(user.tenant).await?;
			crate::server_profiles::lock(&mut tx, user.tenant).await?;
			match resource.as_str() {
				"servers" => {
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
							"Kayıt değişti. Sayfayı yenileyin.",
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
					crate::certificates::remove(&mut config, &form.name, &form.fingerprint)
						.map_err(|_| {
							bad(
								"Varsayılan veya son sertifika silinemez. Önce başka bir sertifikayı varsayılan yapın.",
							)
						})?;
					let code = Uuid::new_v4().to_string();
					config["configCode"] = code.clone().into();
					query(
						"UPDATE servers SET configuration=$3,config_code=$4 WHERE tenant_id=$1 AND id=$2",
					)
					.bind(user.tenant)
					.bind(id)
					.bind(state.store.vault.seal(
						&serde_json::to_vec(&config).map_err(anyhow::Error::from)?,
						&context,
					)?)
					.bind(code)
					.execute(&mut *tx)
					.await?;
				}
				"farms" => {
					let row = query(
						"SELECT version,certificates FROM farms WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
					)
					.bind(user.tenant)
					.bind(id)
					.fetch_optional(&mut *tx)
					.await?
					.ok_or(PanelError(
						StatusCode::NOT_FOUND,
						"Sunucu grubu bulunamadı.",
					))?;
					if row.get::<Uuid, _>("version").to_string() != form.base_code {
						return Err(PanelError(
							StatusCode::CONFLICT,
							"Kayıt değişti. Sayfayı yenileyin.",
						));
					}
					let context = format!("{}:{id}:certificates", user.tenant);
					let bytes: Vec<u8> = row
						.get::<Option<Vec<u8>>, _>("certificates")
						.ok_or(bad("Sertifika bulunamadı."))?;
					let mut shared: serde_json::Value =
						serde_json::from_slice(&state.store.vault.open(&bytes, &context)?)
							.map_err(anyhow::Error::from)?;
					let entries = shared.as_array_mut().ok_or(bad("Sertifika bulunamadı."))?;
					let index = entries
						.iter()
						.position(|entry| {
							crate::certificates::describe(
								&json!({"certificates":[entry["certificate"].clone()]}),
							)
							.iter()
							.any(|(n, _, f)| n == &form.name && f == &form.fingerprint)
						})
						.ok_or(bad("Sertifika bulunamadı."))?;
					entries.remove(index);
					query(
						"UPDATE farms SET certificates=$3,version=gen_random_uuid() WHERE tenant_id=$1 AND id=$2",
					)
					.bind(user.tenant)
					.bind(id)
					.bind(state.store.vault.seal(
						&serde_json::to_vec(&shared).map_err(anyhow::Error::from)?,
						&context,
					)?)
					.execute(&mut *tx)
					.await?;
				}
				_ => return Err(PanelError(StatusCode::NOT_FOUND, "API kaynağı bulunamadı.")),
			}
			auth::audit(&mut tx, &user, "Sertifika kaldırıldı", &id.to_string()).await?;
			tx.commit().await?;
			Ok(axum::Json(json!({"ok":true})).into_response())
		}
		.await,
	)
}

#[derive(Deserialize)]
pub(super) struct RemovalForm {
	#[serde(default)]
	csrf: String,
	name: String,
	#[serde(default)]
	confirmed: bool,
	#[serde(default)]
	version: Option<Uuid>,
}

pub(super) async fn remove(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path((resource, id)): Path<(String, Uuid)>,
	axum::Json(form): axum::Json<RemovalForm>,
) -> Response {
	api_result(remove_result(state, headers, resource, id, form).await)
}

async fn remove_result(
	state: WebState,
	headers: HeaderMap,
	resource: String,
	id: Uuid,
	form: RemovalForm,
) -> Result<Response, PanelError> {
	api_preflight(&state, &headers).await?;
	let (table, permission, action) = match resource.as_str() {
		"tokens" => (
			"access_tokens",
			Permission::Tokens,
			"Erişim anahtarı silindi",
		),
		"profiles" => (
			"access_profiles",
			Permission::Tokens,
			"Erişim profili silindi",
		),
		"server-profiles" => (
			"server_profiles",
			Permission::Write,
			"Sunucu profili silindi",
		),
		"farms" => ("farms", Permission::Write, "Sunucu grubu silindi"),
		"users" | "bots" => (
			"memberships",
			Permission::Admin,
			"Çalışma alanı üyeliği kaldırıldı",
		),
		"notifications" => (
			"notification_channels",
			Permission::Admin,
			"Bildirim kanalı silindi",
		),
		_ => return Err(PanelError(StatusCode::NOT_FOUND, "API kaynağı bulunamadı.")),
	};
	let user = require(&state, &headers, Some(&form.csrf), permission).await?;
	if !form.confirmed {
		return Err(bad("Kalıcı silme işlemini onaylayın."));
	}
	let mut tx = state.store.begin(user.tenant).await?;
	if matches!(resource.as_str(), "server-profiles" | "farms") {
		crate::server_profiles::lock(&mut tx, user.tenant).await?;
	}
	if resource == "notifications" {
		query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
			.bind(format!("{}:notifications", user.tenant))
			.execute(&mut *tx)
			.await?;
	}
	if table == "memberships" {
		query("SELECT id FROM tenants WHERE id=$1 FOR UPDATE")
			.bind(user.tenant)
			.fetch_one(&mut *tx)
			.await?;
		let target = query("SELECT a.email,m.role,a.active,EXISTS(SELECT FROM bots b WHERE b.tenant_id=m.tenant_id AND b.id=m.account_id) AS bot FROM memberships m JOIN accounts a ON a.id=m.account_id WHERE m.tenant_id=$1 AND m.account_id=$2 FOR UPDATE OF m")
			.bind(user.tenant).bind(id).fetch_optional(&mut *tx).await?.ok_or(PanelError(StatusCode::NOT_FOUND,"Kayıt bulunamadı."))?;
		let bot = target.get::<bool, _>("bot");
		if bot != (resource == "bots") {
			return Err(PanelError(StatusCode::NOT_FOUND, "Kayıt bulunamadı."));
		}
		let name = if bot {
			query_scalar::<_, String>(
				"SELECT name FROM bots WHERE tenant_id=$1 AND id=$2 FOR UPDATE",
			)
			.bind(user.tenant)
			.bind(id)
			.fetch_one(&mut *tx)
			.await?
		} else {
			target.get("email")
		};
		if form.name != name {
			return Err(bad("Onay için kayıt adını tam olarak yazın."));
		}
		if id == user.id {
			return Err(bad("Kendi çalışma alanı üyeliğinizi silemezsiniz."));
		}
		let role: String = target.get("role");
		if role == "owner" && !user.is_owner() {
			return Err(PanelError(
				StatusCode::FORBIDDEN,
				"Sahip üyeliğini yalnız sahip kaldırabilir.",
			));
		}
		if target.get::<bool, _>("active") && matches!(role.as_str(), "admin" | "owner") {
			let count: i64 = query_scalar("SELECT count(*) FROM memberships m JOIN accounts a ON a.id=m.account_id WHERE m.tenant_id=$1 AND a.active AND m.role IN ('owner','admin') AND m.account_id<>$2").bind(user.tenant).bind(id).fetch_one(&mut *tx).await?;
			if count == 0 {
				return Err(bad("Kiracının son etkin yöneticisi silinemez."));
			}
			if role == "owner" {
				let count:i64=query_scalar("SELECT count(*) FROM memberships m JOIN accounts a ON a.id=m.account_id WHERE m.tenant_id=$1 AND a.active AND m.role='owner' AND m.account_id<>$2").bind(user.tenant).bind(id).fetch_one(&mut *tx).await?;
				if count == 0 {
					return Err(bad("Kiracının son etkin sahibi silinemez."));
				}
			}
		}
		query("DELETE FROM web_sessions WHERE tenant_id=$1 AND account_id=$2")
			.bind(user.tenant)
			.bind(id)
			.execute(&mut *tx)
			.await?;
		query("DELETE FROM bots WHERE tenant_id=$1 AND id=$2")
			.bind(user.tenant)
			.bind(id)
			.execute(&mut *tx)
			.await?;
		query("DELETE FROM memberships WHERE tenant_id=$1 AND account_id=$2")
			.bind(user.tenant)
			.bind(id)
			.execute(&mut *tx)
			.await?;
		// Accounts and immutable audit actors are global identities, not tenant-owned records.
	} else {
		// Table names are exclusively selected from the fixed match above.
		let row = query(&format!(
			"SELECT * FROM {table} WHERE tenant_id=$1 AND id=$2 FOR UPDATE"
		))
		.bind(user.tenant)
		.bind(id)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or(PanelError(StatusCode::NOT_FOUND, "Kayıt bulunamadı."))?;
		if form.name != row.get::<String, _>("name") {
			return Err(bad("Onay için kayıt adını tam olarak yazın."));
		}
		if matches!(
			resource.as_str(),
			"server-profiles" | "farms" | "notifications"
		) && form.version != Some(row.get("version"))
		{
			return Err(PanelError(
				StatusCode::CONFLICT,
				"Kayıt değişti. Sayfayı yenileyin.",
			));
		}
		match resource.as_str() {
			"tokens" => delete_tokens(&mut tx, user.tenant, &[id]).await?,
			"profiles" => {
				query(
					"UPDATE access_tokens SET profile_id=NULL WHERE tenant_id=$1 AND profile_id=$2",
				)
				.bind(user.tenant)
				.bind(id)
				.execute(&mut *tx)
				.await?;
			}
			"server-profiles" => {
				let used: bool = query_scalar(
					"SELECT EXISTS(SELECT FROM farms WHERE tenant_id=$1 AND server_profile_id=$2)",
				)
				.bind(user.tenant)
				.bind(id)
				.fetch_one(&mut *tx)
				.await?;
				if used {
					return Err(PanelError(
						StatusCode::CONFLICT,
						"Profil bir sunucu grubuna bağlı. Önce grubun Sunucu profili bölümünden Bağımsız seçin.",
					));
				}
			}
			"farms" => {
				let used:bool=query_scalar("SELECT EXISTS(SELECT FROM servers WHERE tenant_id=$1 AND farm_id=$2) OR EXISTS(SELECT FROM access_tokens WHERE tenant_id=$1 AND farm_id=$2) OR EXISTS(SELECT FROM external_publications WHERE tenant_id=$1 AND farm_id=$2)").bind(user.tenant).bind(id).fetch_one(&mut *tx).await?;
				if used {
					return Err(PanelError(
						StatusCode::CONFLICT,
						"Grup kullanımda. Önce bağlı sunucuları taşıyın, gruba bağlı anahtarları düzenleyin veya silin ve yayım hedeflerini kaldırın.",
					));
				}
			}
			"notifications" => {
				let deliveries=query("SELECT lease_until>now() AS busy FROM notification_deliveries WHERE tenant_id=$1 AND channel_id=$2 FOR UPDATE NOWAIT").bind(user.tenant).bind(id).fetch_all(&mut *tx).await.map_err(|error| {
					if error.as_database_error().is_some_and(|db|db.code().as_deref()==Some("55P03")) {PanelError(StatusCode::CONFLICT,"Bildirim gönderimi sürüyor. Tamamlandıktan sonra tekrar deneyin.")} else {error.into()}
				})?;
				if deliveries
					.iter()
					.any(|r| r.get::<Option<bool>, _>("busy") == Some(true))
				{
					return Err(PanelError(
						StatusCode::CONFLICT,
						"Bildirim gönderimi sürüyor. Tamamlandıktan sonra tekrar deneyin.",
					));
				}

				query("DELETE FROM notification_deliveries WHERE tenant_id=$1 AND channel_id=$2")
					.bind(user.tenant)
					.bind(id)
					.execute(&mut *tx)
					.await?;
			}
			_ => unreachable!(),
		}
		query(&format!("DELETE FROM {table} WHERE tenant_id=$1 AND id=$2"))
			.bind(user.tenant)
			.bind(id)
			.execute(&mut *tx)
			.await?;
	}
	auth::audit(&mut tx, &user, action, &id.to_string()).await?;
	tx.commit().await?;
	Ok(axum::Json(json!({"ok":true})).into_response())
}

pub(super) async fn delete_tokens(
	tx: &mut sqlx_core::transaction::Transaction<'_, sqlx_postgres::Postgres>,
	tenant: Uuid,
	ids: &[Uuid],
) -> Result<(), PanelError> {
	for statement in [
		"DELETE FROM ad_rewards WHERE tenant_id=$1 AND session_id IN (SELECT id FROM sessions WHERE tenant_id=$1 AND token_id=ANY($2))",
		"DELETE FROM sessions WHERE tenant_id=$1 AND token_id=ANY($2)",
		"DELETE FROM access_devices WHERE tenant_id=$1 AND token_id=ANY($2)",
		"DELETE FROM access_codes WHERE tenant_id=$1 AND token_id=ANY($2)",
	] {
		query(statement)
			.bind(tenant)
			.bind(ids)
			.execute(&mut **tx)
			.await?;
	}
	// The caller retains the locked tokens until its full transaction is ready.
	Ok(())
}

pub(super) async fn clear_codes(
	State(state): State<WebState>,
	headers: HeaderMap,
	Path(id): Path<Uuid>,
	axum::Json(form): axum::Json<ConfirmForm>,
) -> Response {
	api_result(
		async {
			api_preflight(&state, &headers).await?;
			let user = require(&state, &headers, Some(&form.csrf), Permission::Tokens).await?;
			if !form.confirmed {
				return Err(bad("Erişim kodlarını iptal etmeyi onaylayın."));
			}
			let mut tx = state.store.begin(user.tenant).await?;
			query("SELECT id FROM access_tokens WHERE tenant_id=$1 AND id=$2 FOR UPDATE")
				.bind(user.tenant)
				.bind(id)
				.fetch_optional(&mut *tx)
				.await?
				.ok_or(PanelError(StatusCode::NOT_FOUND, "Anahtar bulunamadı."))?;
			query("DELETE FROM access_codes WHERE tenant_id=$1 AND token_id=$2")
				.bind(user.tenant)
				.bind(id)
				.execute(&mut *tx)
				.await?;
			auth::audit(
				&mut tx,
				&user,
				"Erişim kodları iptal edildi",
				&id.to_string(),
			)
			.await?;
			tx.commit().await?;
			Ok(axum::Json(json!({"ok":true})).into_response())
		}
		.await,
	)
}
