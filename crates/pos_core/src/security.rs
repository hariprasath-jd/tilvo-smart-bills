use sha2::{Digest, Sha256};

const HASH_ITERATIONS: u32 = 25_000;

/// Generate a cryptographically random hex string of `byte_len` bytes.
pub fn random_hex(byte_len: usize) -> String {
    let mut buf = vec![0u8; byte_len];
    // getrandom supports Windows 7 SP1 via RtlGenRandom (SystemFunction036).
    getrandom::getrandom(&mut buf).expect("OS CSPRNG unavailable");
    hex::encode(buf)
}

/// Hash a password using iterated salted SHA-256 (zero external C/OpenSSL deps).
/// Format: `iter$salt_hex$digest_hex`
pub fn hash_password(password: &str) -> String {
    let salt_hex = random_hex(16);
    let digest = stretch_hash(password, &salt_hex, HASH_ITERATIONS);
    format!("{}${}${}", HASH_ITERATIONS, salt_hex, digest)
}

/// Verify a plaintext password against a stored `iter$salt_hex$digest_hex` string.
pub fn verify_password(password: &str, stored: &str) -> bool {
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
    let actual_hex = stretch_hash(password, salt_hex, iters);
    constant_time_eq(actual_hex.as_bytes(), expected_hex.as_bytes())
}

fn stretch_hash(password: &str, salt_hex: &str, iterations: u32) -> String {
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

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
