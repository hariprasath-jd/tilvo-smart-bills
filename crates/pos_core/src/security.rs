use sha2::{Digest, Sha256};

#[cfg(not(debug_assertions))]
const PBKDF2_ITERATIONS: u32 = 100_000;
#[cfg(debug_assertions)]
const PBKDF2_ITERATIONS: u32 = 10_000;

/// Fallible cryptographically random hex generator.
pub fn try_random_hex(byte_len: usize) -> Result<String, getrandom::Error> {
    let mut buf = vec![0u8; byte_len];
    // getrandom supports Windows 7 SP1 via RtlGenRandom (SystemFunction036).
    getrandom::getrandom(&mut buf)?;
    let out = hex::encode(&buf);
    volatile_zero(&mut buf);
    Ok(out)
}

/// Generate a cryptographically random hex string of `byte_len` bytes.
pub fn random_hex(byte_len: usize) -> String {
    try_random_hex(byte_len).expect("OS CSPRNG unavailable")
}

/// Best-effort volatile zeroization of sensitive byte slices without extra dependencies.
pub fn volatile_zero(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe {
            std::ptr::write_volatile(b, 0);
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// Compute lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Hash a password using PBKDF2-HMAC-SHA256 (zero external C/OpenSSL deps).
/// Format: `pbkdf2$iter$salt_hex$digest_hex`
pub fn hash_password(password: &str) -> String {
    let salt_hex = random_hex(16);
    let mut digest = pbkdf2_hmac_sha256(password.as_bytes(), salt_hex.as_bytes(), PBKDF2_ITERATIONS);
    let digest_hex = hex::encode(digest);
    volatile_zero(&mut digest);
    format!("pbkdf2${}${}${}", PBKDF2_ITERATIONS, salt_hex, digest_hex)
}

/// Return true if a stored password hash uses an older format or lower iteration count.
pub fn needs_rehash(stored: &str) -> bool {
    let mut parts = stored.split('$');
    match (parts.next(), parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some("pbkdf2"), Some(iter_str), Some(_), Some(_), None) => {
            iter_str.parse::<u32>().map(|n| n < PBKDF2_ITERATIONS).unwrap_or(true)
        }
        _ => true,
    }
}

/// Verify a plaintext password against either `pbkdf2$iter$salt$hex` or legacy `iter$salt$hex`.
pub fn verify_password(password: &str, stored: &str) -> bool {
    if let Some(rest) = stored.strip_prefix("pbkdf2$") {
        let mut parts = rest.split('$');
        let (Some(iter_str), Some(salt_hex), Some(expected_hex), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        let Ok(iters) = iter_str.parse::<u32>() else {
            return false;
        };
        if iters == 0 || iters > 500_000 {
            return false;
        }
        let mut actual = pbkdf2_hmac_sha256(password.as_bytes(), salt_hex.as_bytes(), iters);
        let actual_hex = hex::encode(actual);
        volatile_zero(&mut actual);
        return constant_time_eq(actual_hex.as_bytes(), expected_hex.as_bytes());
    }

    let mut parts = stored.split('$');
    let (Some(iter_str), Some(salt_hex), Some(expected_hex), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let Ok(iters) = iter_str.parse::<u32>() else {
        return false;
    };
    if iters == 0 || iters > 500_000 {
        return false;
    }
    let actual_hex = stretch_hash_legacy(password, salt_hex, iters);
    constant_time_eq(actual_hex.as_bytes(), expected_hex.as_bytes())
}

/// Dummy verification to equalize timing when a username does not exist.
pub fn verify_dummy(password: &str) {
    let mut out = pbkdf2_hmac_sha256(
        password.as_bytes(),
        b"00000000000000000000000000000000",
        PBKDF2_ITERATIONS,
    );
    volatile_zero(&mut out);
}

fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut k_pad = [0u8; 64];
    if key.len() > 64 {
        let digest = Sha256::digest(key);
        k_pad[..32].copy_from_slice(&digest);
    } else {
        k_pad[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k_pad[i];
        opad[i] ^= k_pad[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut res = [0u8; 32];
    res.copy_from_slice(&out);
    volatile_zero(&mut k_pad);
    res
}

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&1u32.to_be_bytes());
    let mut u = hmac_sha256(password, &salt_block);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac_sha256(password, &u);
        for i in 0..32 {
            out[i] ^= u[i];
        }
    }
    volatile_zero(&mut u);
    out
}

fn stretch_hash_legacy(password: &str, salt_hex: &str, iterations: u32) -> String {
    let mut hasher = Sha256::new();
    hasher.update(salt_hex.as_bytes());
    hasher.update(b":");
    hasher.update(password.as_bytes());
    let mut state = hasher.finalize();

    for _ in 1..iterations {
        let mut h = Sha256::new();
        h.update(state);
        h.update(salt_hex.as_bytes());
        state = h.finalize();
    }
    hex::encode(state)
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_hash_verify_and_rehash_detection() {
        let h = hash_password("S3cur3!Pass");
        assert!(h.starts_with("pbkdf2$"));
        assert!(verify_password("S3cur3!Pass", &h));
        assert!(!verify_password("wrong", &h));
        assert!(!needs_rehash(&h));

        let legacy = format!("25000$00112233445566778899aabbccddeeff${}", stretch_hash_legacy("oldpw", "00112233445566778899aabbccddeeff", 25_000));
        assert!(verify_password("oldpw", &legacy));
        assert!(!verify_password("nope", &legacy));
        assert!(needs_rehash(&legacy));
    }

    #[test]
    fn constant_time_eq_and_malformed_hashes() {
        assert!(constant_time_eq(b"abcdef", b"abcdef"));
        assert!(!constant_time_eq(b"abcdef", b"abcdeg"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!verify_password("pw", "pbkdf2$0$salt$hash"));
        assert!(!verify_password("pw", "pbkdf2$999999$salt$hash"));
        assert!(!verify_password("pw", "garbage"));
        let r1 = try_random_hex(16).unwrap();
        let r2 = try_random_hex(16).unwrap();
        assert_eq!(r1.len(), 32);
        assert_ne!(r1, r2);
    }

    #[test]
    fn rfc6070_style_hmac_sha256_vector() {
        // RFC 4231 Test Case 2: key="Jefe", data="what do ya want for nothing?"
        let mac = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex::encode(mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }
}
