//! VpnHood version-1 access codes: version, decimal checksum, 18 random characters.
pub fn generate() -> String {
	const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
	let mut body = String::with_capacity(18);
	while body.len() < 18 {
		for byte in crate::crypto::random::<32>() {
			// Reject the incomplete final bucket instead of introducing modulo bias.
			if byte < 248 {
				body.push(ALPHABET[usize::from(byte) % ALPHABET.len()] as char);
				if body.len() == 18 {
					break;
				}
			}
		}
	}
	let mut checksum: u32 = body.bytes().map(u32::from).sum();
	while checksum >= 10 {
		checksum = checksum
			.to_string()
			.bytes()
			.map(|b| u32::from(b - b'0'))
			.sum();
	}
	format!("1{checksum}{body}")
}

#[cfg(test)]
mod tests {
	#[test]
	fn codes_match_the_native_client_shape_and_checksum() {
		let mut codes = std::collections::HashSet::new();
		for _ in 0..1000 {
			let code = super::generate();
			assert_eq!(code.len(), 20);
			assert!(code.bytes().all(|b| b.is_ascii_alphanumeric()));
			assert_eq!(&code[..1], "1");
			let sum: u32 = code[2..].bytes().map(u32::from).sum();
			let checksum = 1 + (sum - 1) % 9;
			assert_eq!(u32::from(code.as_bytes()[1] - b'0'), checksum);
			assert!(codes.insert(code));
		}
	}
}
