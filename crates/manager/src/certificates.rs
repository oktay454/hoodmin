use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use openssl::{
	asn1::{Asn1Time, Asn1TimeRef},
	hash::MessageDigest,
	pkcs12::Pkcs12,
};
use serde_json::{Value, json};

/// Validate and normalize an uploaded PFX. Stored PFX has no password because .NET CertificateData has no password field.
pub fn import_pfx(encoded: &str, password: &str, tls_name: &str) -> Result<(Value, String)> {
	ensure!(
		encoded.len() <= 350_000 && password.len() <= 1024,
		"PFX boyutu geçersiz"
	);
	let raw = STANDARD.decode(encoded)?;
	ensure!(raw.len() <= 256 * 1024, "PFX en fazla 256 KiB olabilir");
	let parsed = Pkcs12::from_der(&raw)?.parse2(password)?;
	let key = parsed
		.pkey
		.ok_or_else(|| anyhow::anyhow!("PFX özel anahtarı eksik"))?;
	let cert = parsed
		.cert
		.ok_or_else(|| anyhow::anyhow!("PFX sertifikası eksik"))?;
	let public = cert.public_key()?;
	ensure!(
		key.public_eq(&public),
		"Sertifika ve özel anahtar eşleşmiyor"
	);
	let now = Asn1Time::days_from_now(0)?;
	ensure!(
		cert.not_after() > now.as_ref() && cert.not_before() <= now.as_ref(),
		"Sertifikanın geçerlilik zamanı uygun değil"
	);
	let mut builder = Pkcs12::builder();
	builder.name(tls_name).pkey(&key).cert(&cert);
	if let Some(chain) = parsed.ca {
		builder.ca(chain);
	}
	let pfx = builder.build2("")?.to_der()?;
	let hash = STANDARD.encode(cert.digest(MessageDigest::sha1())?);
	Ok((
		json!({"commonName":tls_name,"rawData":STANDARD.encode(pfx)}),
		hash,
	))
}
fn timestamp(value: &Asn1TimeRef) -> Option<String> {
	let epoch = Asn1Time::from_unix(0).ok()?;
	let delta = epoch.diff(value).ok()?;
	let seconds = i64::from(delta.days) * 86400 + i64::from(delta.secs);
	Some(chrono::DateTime::from_timestamp(seconds, 0)?.to_rfc3339())
}
pub fn describe(config: &Value) -> Vec<(String, String, String)> {
	config["certificates"]
		.as_array()
		.into_iter()
		.flatten()
		.filter_map(|value| {
			let raw = STANDARD.decode(value["rawData"].as_str()?).ok()?;
			let parsed = Pkcs12::from_der(&raw).ok()?.parse2("").ok()?;
			let cert = parsed.cert?;
			Some((
				value["commonName"].as_str()?.to_owned(),
				timestamp(cert.not_after())?,
				cert.digest(MessageDigest::sha256())
					.ok()?
					.iter()
					.map(|v| format!("{v:02X}"))
					.collect::<Vec<_>>()
					.join(":"),
			))
		})
		.collect()
}

pub fn dns_name(value: &Value) -> Option<String> {
	let raw = STANDARD.decode(value["rawData"].as_str()?).ok()?;
	let parsed = Pkcs12::from_der(&raw).ok()?.parse2("").ok()?;
	let cert = parsed.cert?;
	cert.subject_alt_names()
		.and_then(|names| {
			names
				.iter()
				.find_map(|name| name.dnsname().map(str::to_owned))
		})
		.or_else(|| {
			cert.subject_name()
				.entries_by_nid(openssl::nid::Nid::COMMONNAME)
				.next()
				.and_then(|entry| entry.data().to_string().ok())
		})
}
fn certificate_hash(value: &Value) -> Option<String> {
	let raw = STANDARD.decode(value["rawData"].as_str()?).ok()?;
	let cert = Pkcs12::from_der(&raw).ok()?.parse2("").ok()?.cert?;
	Some(STANDARD.encode(cert.digest(MessageDigest::sha1()).ok()?))
}
/// Remove a certificate only after identifying its exact public fingerprint.
pub fn remove(config: &mut Value, name: &str, fingerprint: &str) -> Result<()> {
	let entries = config["certificates"]
		.as_array()
		.ok_or_else(|| anyhow::anyhow!("Sertifika listesi eksik"))?;
	let index = entries
		.iter()
		.position(|entry| {
			describe(&json!({"certificates":[entry]}))
				.iter()
				.any(|(n, _, f)| n == name && f == fingerprint)
		})
		.ok_or_else(|| anyhow::anyhow!("Sertifika bulunamadı"))?;
	ensure!(
		entries.len() > 1
			&& index != 0
			&& certificate_hash(&entries[index]).as_deref()
				!= config["publicServerToken"]["ch"].as_str(),
		"Varsayılan veya son sertifika silinemez. Önce başka bir sertifikayı varsayılan yapın."
	);
	config["certificates"].as_array_mut().unwrap().remove(index);
	Ok(())
}
/// Native TLS listeners select an exact X509 DNS name, then fall back to the first certificate.
/// Preserve the VPN connection address when replacing the default certificate.
pub fn attach(
	config: &mut Value,
	certificate: Value,
	hash: &str,
	make_default: bool,
) -> Result<()> {
	let hostname = config["publicServerToken"]["hname"]
		.as_str()
		.unwrap_or_default()
		.to_owned();
	let advertised_hash = config["publicServerToken"]["ch"]
		.as_str()
		.unwrap_or_default()
		.to_owned();
	let certificate_dns =
		dns_name(&certificate).ok_or_else(|| anyhow::anyhow!("Sertifika DNS adı okunamadı"))?;
	let items = config["certificates"]
		.as_array_mut()
		.ok_or_else(|| anyhow::anyhow!("Sertifika listesi eksik"))?;
	let replacing = items.iter().any(|old| {
		dns_name(old).is_some_and(|dns| dns.eq_ignore_ascii_case(&certificate_dns))
			&& certificate_hash(old).as_deref() == Some(advertised_hash.as_str())
	});
	let make_default = make_default || replacing;
	items.retain(|old| {
		let old_dns = dns_name(old);
		old["commonName"] != certificate["commonName"]
			&& old_dns.as_ref().is_none_or(|dns| {
				!dns.eq_ignore_ascii_case(&certificate_dns)
					&& !(make_default && dns.eq_ignore_ascii_case(&hostname))
			})
	});
	ensure!(items.len() < 16, "En fazla 16 sertifika yüklenebilir");
	if make_default {
		items.insert(0, certificate);
	} else {
		items.push(certificate);
	}
	if make_default || certificate_dns.eq_ignore_ascii_case(&hostname) {
		config["publicServerToken"]["ch"] = hash.into();
		config["publicServerToken"]["ct"] = json!(chrono::Utc::now());
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn certificate_dates_are_explicit_utc_instants() {
		for (asn1, expected) in [
			("20271203021151Z", "2027-12-03T02:11:51+00:00"),
			("19700101000000Z", "1970-01-01T00:00:00+00:00"),
			("19691231235959Z", "1969-12-31T23:59:59+00:00"),
		] {
			let time = Asn1Time::from_str_x509(asn1).unwrap();
			assert_eq!(timestamp(&time).as_deref(), Some(expected));
		}
	}
	#[test]
	fn certificate_replacement_preserves_dns_resolution() {
		let mut config = crate::management::make_config("vpn.example.test", 443).unwrap();
		let replacement = crate::management::make_config("certificate.example.test", 443).unwrap();
		let hash = replacement["publicServerToken"]["ch"].as_str().unwrap();
		attach(
			&mut config,
			replacement["certificates"][0].clone(),
			hash,
			true,
		)
		.unwrap();
		assert_eq!(config["publicServerToken"]["hname"], "vpn.example.test");
		assert_eq!(config["publicServerToken"]["isv"], true);
		assert_eq!(config["publicServerToken"]["ch"], hash);
	}
	#[test]
	fn certificate_replacement_preserves_ip_endpoint_strategy() {
		let mut config = crate::management::make_config("203.0.113.7", 443).unwrap();
		let endpoint = config["publicServerToken"]["ep"].clone();
		let replacement = crate::management::make_config("certificate.example.test", 443).unwrap();
		attach(
			&mut config,
			replacement["certificates"][0].clone(),
			replacement["publicServerToken"]["ch"].as_str().unwrap(),
			true,
		)
		.unwrap();
		assert_eq!(config["publicServerToken"]["isv"], false);
		assert_eq!(config["publicServerToken"]["ep"], endpoint);
	}
}
