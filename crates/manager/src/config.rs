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
	pub trusted_proxies: Vec<TrustedProxy>,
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
#[derive(Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TrustedProxy {
	Address(IpAddr),
	Network(ipnet::IpNet),
}
impl FromStr for TrustedProxy {
	type Err = ipnet::AddrParseError;
	fn from_str(value: &str) -> std::result::Result<Self, Self::Err> {
		match value.parse() {
			Ok(ip) => Ok(Self::Address(ip)),
			Err(_) => value.parse().map(Self::Network),
		}
	}
}
impl TrustedProxy {
	pub fn contains(&self, peer: IpAddr) -> bool {
		let peer = normalize_ip(peer);
		match self {
			Self::Address(ip) => normalize_ip(*ip) == peer,
			Self::Network(ipnet::IpNet::V6(network))
				if network.prefix_len() >= 96 && network.addr().to_ipv4_mapped().is_some() =>
			{
				match peer {
					IpAddr::V4(ip) => network.contains(&ip.to_ipv6_mapped()),
					IpAddr::V6(_) => false,
				}
			}
			Self::Network(network) => network.contains(&peer),
		}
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
	sqlx_core::query::query("SELECT t.id,s.id,k.id,w.token_hash,b.id,p.id,a.id,a.native_state,f.server_profile_id FROM tenants t,servers s,access_tokens k,web_sessions w,bots b,external_publications p,acme_orders a,farms f,vault_state v,notification_channels nc WHERE FALSE").execute(pool).await?;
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
	fn network_listener_does_not_require_trusted_proxies() {
		let mut settings = Settings::default();
		assert!(settings.validate().is_ok());
		settings.listen = "192.0.2.20:3080".parse().unwrap();
		assert!(settings.validate().is_ok());
		settings.trusted_proxies = vec!["192.0.2.10".parse().unwrap()];
		assert!(settings.validate().is_ok());
		settings.listen = "0.0.0.0:3080".parse().unwrap();
		assert!(settings.validate().is_ok());
		settings.trusted_proxies = vec!["0.0.0.0/0".parse().unwrap(); 128];
		settings.trusted_proxies.push("::/0".parse().unwrap());
		assert!(settings.validate().is_ok());
	}
	#[test]
	fn proxy_ranges_preserve_ip_compatibility_and_match_boundaries() {
		for (network, first, last, outside) in [
			(
				"192.0.2.10",
				"192.0.2.10",
				"::ffff:192.0.2.10",
				"192.0.2.11",
			),
			(
				"192.0.2.0/24",
				"192.0.2.0",
				"::ffff:192.0.2.255",
				"192.0.3.0",
			),
			(
				"::ffff:192.0.2.0/120",
				"192.0.2.0",
				"::ffff:192.0.2.255",
				"192.0.3.0",
			),
			("2001:db8::/126", "2001:db8::", "2001:db8::3", "2001:db8::4"),
			("192.0.2.10/32", "192.0.2.10", "192.0.2.10", "192.0.2.11"),
			(
				"2001:db8::1/128",
				"2001:db8::1",
				"2001:db8::1",
				"2001:db8::2",
			),
			("0.0.0.0/0", "0.0.0.0", "255.255.255.255", "2001:db8::1"),
			(
				"::/0",
				"::",
				"ffff:ffff:ffff:ffff:ffff:ffff:ffff:ffff",
				"192.0.2.10",
			),
		] {
			let proxy: TrustedProxy = network.parse().unwrap();
			assert!(proxy.contains(first.parse().unwrap()), "{network}: {first}");
			assert!(proxy.contains(last.parse().unwrap()), "{network}: {last}");
			assert!(
				!proxy.contains(outside.parse().unwrap()),
				"{network}: {outside}"
			);
			let encoded = serde_json::to_string(&proxy).unwrap();
			let decoded: TrustedProxy = serde_json::from_str(&encoded).unwrap();
			assert!(decoded.contains(first.parse().unwrap()));
		}
		for invalid in ["192.0.2.0/33", "2001:db8::/129", "invalid", "192.0.2.0/-1"] {
			assert!(invalid.parse::<TrustedProxy>().is_err());
			assert!(
				serde_json::from_value::<Settings>(serde_json::json!({
					"trusted_proxies": [invalid]
				}))
				.is_err()
			);
		}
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
