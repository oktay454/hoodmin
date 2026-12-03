use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sqlx_core::row::Row;
use sqlx_postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgSslMode};
use std::{
	net::{IpAddr, SocketAddr},
	path::{Path, PathBuf},
	str::FromStr,
	time::Duration,
};

pub const DEFAULT_FILE: &str = "/etc/hoodmin/hoodmin.json";
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
	pub database_url: Option<String>,
	pub backup: crate::retention::Policy,
	pub web: crate::frontend::WebSettings,
	pub master_key_file: PathBuf,
	pub public_origin: String,
	pub listen: SocketAddr,
	pub trusted_proxies: Vec<IpAddr>,
}
impl Default for Settings {
	fn default() -> Self {
		Self {
			database_url: None,
			backup: Default::default(),
			web: Default::default(),
			master_key_file: "/var/lib/hoodmin/master.key".into(),
			public_origin: "https://hoodmin.example.invalid".into(),
			listen: "127.0.0.1:3080".parse().expect("loopback"),
			trusted_proxies: Vec::new(),
		}
	}
}
impl Settings {
	pub fn load(path: &Path) -> Result<Self> {
		use std::os::unix::fs::PermissionsExt;
		let metadata = std::fs::metadata(path).context("Yapılandırma dosyası okunamadı.")?;
		ensure!(
			metadata.permissions().mode() & 0o027 == 0,
			"Yapılandırma dosyası yalnız sahibince yazılabilir ve herkese kapalı olmalı (0640)."
		);
		serde_json::from_slice(&std::fs::read(path)?)
			.map_err(|_| anyhow::anyhow!("Yapılandırma JSON biçimi geçersiz."))
	}
	pub fn validate(&self) -> Result<()> {
		self.validate_listen(self.listen)?;
		validate_origin(&self.public_origin)?;
		self.backup.validate()?;
		ensure!(
			self.web.directory.is_absolute(),
			"Statik arayüz dizini mutlak yol olmalı."
		);
		if let Some(url) = &self.database_url {
			database_options(url)?;
		}
		Ok(())
	}
	pub fn validate_listen(&self, listen: SocketAddr) -> Result<()> {
		ensure!(
			self.trusted_proxies.len() <= 64
				&& self.trusted_proxies.iter().all(|ip| {
					let ip = normalize_ip(*ip);
					!ip.is_unspecified() && !ip.is_multicast()
				}),
			"Güvenilir vekiller en fazla 64 adet tekil IP adresi olmalı."
		);
		ensure!(
			normalize_ip(listen.ip()).is_loopback() || !self.trusted_proxies.is_empty(),
			"Ağ üzerinde dinlemek için trusted_proxies alanına Nginx'in kaynak IP adresini ekleyin."
		);
		Ok(())
	}
	pub fn db(&self) -> Result<&str> {
		self.database_url
			.as_deref()
			.filter(|s| !s.is_empty())
			.context("Veritabanı yapılandırılmadı. hoodmin-cli config set kullanın.")
	}
	pub fn vault(&self) -> Result<crate::crypto::Vault> {
		use std::os::unix::fs::PermissionsExt;
		let metadata =
			std::fs::metadata(&self.master_key_file).context("Ana anahtar dosyası okunamadı.")?;
		ensure!(
			metadata.permissions().mode() & 0o077 == 0,
			"Ana anahtar dosyası 0600 olmalı."
		);
		ensure!(metadata.len() <= 16384, "Anahtar dosyası çok büyük.");
		crate::crypto::Vault::from_bytes(&std::fs::read(&self.master_key_file)?)
	}
}
pub fn normalize_ip(ip: IpAddr) -> IpAddr {
	match ip {
		IpAddr::V6(ip) => ip
			.to_ipv4_mapped()
			.map(IpAddr::V4)
			.unwrap_or(IpAddr::V6(ip)),
		ip => ip,
	}
}
pub fn validate_origin(value: &str) -> Result<()> {
	let url = url::Url::parse(value).map_err(|_| anyhow::anyhow!("HTTPS adresi geçersiz."))?;
	ensure!(
		url.scheme() == "https"
			&& url.host_str().is_some()
			&& url.username().is_empty()
			&& url.password().is_none()
			&& url.path() == "/"
			&& url.query().is_none()
			&& url.fragment().is_none()
			&& !value.ends_with('/'),
		"Yalnız HTTPS kök adresi kullanılabilir; yol veya sonda / eklemeyin."
	);
	Ok(())
}
pub fn database_options(value: &str) -> Result<PgConnectOptions> {
	ensure!(
		value.starts_with("postgresql:") || value.starts_with("postgres:"),
		"PostgreSQL bağlantı dizesi gerekli."
	);
	let options = PgConnectOptions::from_str(value)
		.map_err(|_| anyhow::anyhow!("PostgreSQL bağlantı dizesi geçersiz."))?;
	ensure!(
		options.get_database().is_some_and(|s| !s.is_empty()),
		"Veritabanı adı açıkça belirtilmeli."
	);
	ensure!(
		options.get_socket().is_some() || matches!(options.get_ssl_mode(), PgSslMode::VerifyFull),
		"TCP veritabanı bağlantısında sslmode=verify-full zorunludur."
	);
	Ok(options.application_name("hoodmin"))
}
pub async fn pool(value: &str) -> Result<PgPool> {
	Ok(PgPoolOptions::new()
		.max_connections(12)
		.acquire_timeout(Duration::from_secs(3))
		.after_connect(|conn, _| {
			Box::pin(async move {
				let row = sqlx_core::query::query(
					"SELECT rolsuper,rolbypassrls FROM pg_roles WHERE rolname=current_user",
				)
				.fetch_one(&mut *conn)
				.await?;
				if row.get::<bool, _>("rolsuper") || row.get::<bool, _>("rolbypassrls") {
					tracing::error!(
						"Veritabanı uygulama rolü süper kullanıcı veya BYPASSRLS olamaz."
					);
					return Err(sqlx_core::error::Error::Protocol(
						"Hoodmin uygulama rolü RLS atlayamaz.".into(),
					));
				}
				Ok(())
			})
		})
		.connect_with(database_options(value)?)
		.await?)
}
pub async fn check_schema(pool: &PgPool) -> Result<()> {
	crate::schema::check(pool).await?;
	sqlx_core::query::query("SELECT t.id,s.id,k.id,w.token_hash,b.id,p.id,a.id,f.server_profile_id FROM tenants t,servers s,access_tokens k,web_sessions w,bots b,external_publications p,acme_orders a,farms f,vault_state v,notification_channels nc WHERE FALSE").execute(pool).await?;
	Ok(())
}
pub fn redact(error: &anyhow::Error, database_url: Option<&str>) -> String {
	let mut message = format!("{error:#}");
	if let Some(dsn) = database_url {
		message = message.replace(dsn, "[bağlantı dizesi gizlendi]");
		if let Ok(url) = url::Url::parse(dsn)
			&& let Some(password) = url.password().filter(|p| !p.is_empty())
		{
			message = message.replace(password, "[gizli]");
			let plain = percent_encoding::percent_decode_str(password).decode_utf8_lossy();
			message = message.replace(plain.as_ref(), "[gizli]");
		}
	}
	message
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn network_listener_requires_explicit_proxy_ips() {
		let mut settings = Settings::default();
		assert!(settings.validate().is_ok());
		settings.listen = "192.0.2.20:3080".parse().unwrap();
		assert!(settings.validate().is_err());
		settings.trusted_proxies = vec!["192.0.2.10".parse().unwrap()];
		assert!(settings.validate().is_ok());
		settings.listen = "0.0.0.0:3080".parse().unwrap();
		assert!(settings.validate().is_ok());
		settings.trusted_proxies = vec!["0.0.0.0".parse().unwrap()];
		assert!(settings.validate().is_err());
		settings.trusted_proxies = vec!["ff02::1".parse().unwrap()];
		assert!(settings.validate().is_err());
	}
	#[test]
	fn remote_database_requires_verified_tls() {
		assert!(
			database_options("postgresql://hoodmin@db.example/hoodmin?sslmode=verify-full").is_ok()
		);
		assert!(
			database_options("postgresql://hoodmin@db.example/hoodmin?sslmode=disable").is_err()
		);
		assert!(
			database_options("postgresql:///hoodmin?host=/var/run/postgresql&user=hoodmin").is_ok()
		);
		let error = anyhow::anyhow!("password secret%21 / secret!");
		assert!(
			!redact(
				&error,
				Some("postgresql://app:secret%21@db.example/hoodmin")
			)
			.contains("secret")
		);
	}
}
