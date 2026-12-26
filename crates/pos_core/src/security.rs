use sha2::{Digest, Sha256};

const LEGACY_HASH_ITERATIONS: u32 = 25_000;
#[cfg(not(debug_assertions))]
const PBKDF2_ITERATIONS: u32 = 100_000;
#[cfg(debug_assertions)]
const PBKDF2_ITERATIONS: u32 = 10_000;

/// Generate a cryptographically random hex string of `byte_len` bytes.
pub fn random_hex(byte_len: usize) -> String {
    let mut buf = vec![0u8; byte_len];
    // getrandom supports Windows 7 SP1 via RtlGenRandom (SystemFunction036).
    getrandom::getrandom(&mut buf).expect("OS CSPRNG unavailable");
    hex::encode(buf)
}

/// Compute lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Hash a password using PBKDF2-HMAC-SHA256 (zero external C/OpenSSL deps).
/// Format: `pbkdf2$iter$salt_hex$digest_hex`
pub fn hash_password(password: &str) -> String {
    let salt_hex = random_hex(16);
    let digest = pbkdf2_hmac_sha256(password.as_bytes(), salt_hex.as_bytes(), PBKDF2_ITERATIONS);
    format!("pbkdf2${}${}${}", PBKDF2_ITERATIONS, salt_hex, hex::encode(digest))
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
        let actual_hex = hex::encode(pbkdf2_hmac_sha256(
            password.as_bytes(),
            salt_hex.as_bytes(),
            iters,
        ));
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
    let _ = pbkdf2_hmac_sha256(password.as_bytes(), b"00000000000000000000000000000000", LEGACY_HASH_ITERATIONS);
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
