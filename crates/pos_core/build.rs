use sha2::{Digest, Sha256};
use std::env;

const PBKDF2_ITERATIONS: u32 = 100_000;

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

fn hash_password(password: &str) -> String {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf).expect("OS CSPRNG unavailable during build");
    let salt_hex = hex::encode(buf);
    let digest = pbkdf2_hmac_sha256(password.as_bytes(), salt_hex.as_bytes(), PBKDF2_ITERATIONS);
    format!("pbkdf2${}${}${}", PBKDF2_ITERATIONS, salt_hex, hex::encode(digest))
}

fn main() {
    println!("cargo:rerun-if-env-changed=TILVO_SU_ADMIN_USER");
    println!("cargo:rerun-if-env-changed=TILVO_SU_ADMIN_DISPLAY");
    println!("cargo:rerun-if-env-changed=TILVO_SU_ADMIN_PASSWORD");
    println!("cargo:rerun-if-env-changed=TILVO_SU_ADMIN_PASSWORD_HASH");

    let user = env::var("TILVO_SU_ADMIN_USER")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "suadmin".to_string());
    let display = env::var("TILVO_SU_ADMIN_DISPLAY")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Super Admin".to_string());

    let pre_hash = env::var("TILVO_SU_ADMIN_PASSWORD_HASH")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let plain_pw = env::var("TILVO_SU_ADMIN_PASSWORD")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let computed_hash = if let Some(h) = pre_hash {
        h
    } else if let Some(pw) = plain_pw {
        hash_password(&pw)
    } else {
        String::new()
    };

    if !computed_hash.is_empty() {
        println!("cargo:rustc-env=TILVO_BUILD_SU_USER={}", user);
        println!("cargo:rustc-env=TILVO_BUILD_SU_DISPLAY={}", display);
        println!("cargo:rustc-env=TILVO_BUILD_SU_HASH={}", computed_hash);
    }
}
