//! Explicit root recovery when all human authenticators have been lost.
use crate::config::Settings;
use anyhow::{Result, ensure};
use sqlx_core::{query::query, row::Row};
use std::{
	io::Write,
	process::{Command, Stdio},
};
pub async fn reset(settings: &Settings, email: &str, confirmed: bool, peer: bool) -> Result<()> {
	ensure!(confirmed, "Güvenlik sıfırlaması için --confirmed gerekli.");
	let email = crate::auth::email(email)?;
	let options = crate::config::database_options(settings.db()?)?;
	if !peer {
		crate::cli::root()?;
		if options.get_socket().is_some() {
			let mut child = Command::new("runuser")
				.args(["-u", options.get_username(), "--"])
				.arg(std::env::current_exe()?)
				.args([
					"auth-reset",
					"--email",
					&email,
					"--confirmed",
					"--peer-helper",
				])
				.stdin(Stdio::piped())
				.spawn()?;
			child
				.stdin
				.take()
				.unwrap()
				.write_all(&serde_json::to_vec(settings)?)?;
			ensure!(
				child.wait()?.success(),
				"Yerel güvenlik sıfırlaması tamamlanamadı."
			);
			return Ok(());
		}
	} else {
		use std::os::unix::fs::MetadataExt;
		let name = Command::new("id").arg("-un").output()?;
		let uid = Command::new("id").arg("-u").output()?;
		ensure!(
			options.get_socket().is_some()
				&& String::from_utf8(name.stdout)?.trim() == options.get_username()
				&& String::from_utf8(uid.stdout)?.trim().parse::<u32>()?
					== std::fs::metadata(&settings.master_key_file)?.uid(),
			"Geçersiz yerel kurtarma yardımcısı."
		);
	}
	let pool = crate::config::pool(settings.db()?).await?;
	let mut tx = pool.begin().await?;
	query("SELECT pg_advisory_xact_lock_shared($1)")
		.bind(crate::rotation::LOCK)
		.execute(&mut *tx)
		.await?;
	let account = query("SELECT id,default_tenant_id FROM accounts WHERE email=$1 FOR UPDATE")
		.bind(&email)
		.fetch_optional(&mut *tx)
		.await?
		.ok_or_else(|| anyhow::anyhow!("Hesap bulunamadı."))?;
	let id: uuid::Uuid = account.get("id");
	query("SELECT set_config('app.tenant_id',$1,true)")
		.bind(
			account
				.get::<uuid::Uuid, _>("default_tenant_id")
				.to_string(),
		)
		.execute(&mut *tx)
		.await?;
	for table in [
		"account_security",
		"account_passkeys",
		"auth_challenges",
		"web_sessions",
	] {
		query(&format!("DELETE FROM {table} WHERE account_id=$1"))
			.bind(id)
			.execute(&mut *tx)
			.await?;
	}
	query("UPDATE accounts SET auth_version=gen_random_uuid() WHERE id=$1")
		.bind(id)
		.execute(&mut *tx)
		.await?;
	query("INSERT INTO audit_events(tenant_id,actor_email,action,resource) VALUES($1,'root','Hesap güvenliği root tarafından sıfırlandı',$2)").bind(account.get::<uuid::Uuid,_>("default_tenant_id")).bind(id.to_string()).execute(&mut *tx).await?;
	tx.commit().await?;
	println!(
		"TOTP, kurtarma kodları, geçiş anahtarları ve panel oturumları sıfırlandı. Hesap parolası korunuyor."
	);
	Ok(())
}
