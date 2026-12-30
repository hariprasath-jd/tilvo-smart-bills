use sha2::{Digest, Sha256};
use std::env;

const PBKDF2_ITERATIONS: u32 = 300_000;

/// The two hash states that depend only on the key, so each round hashes just two short blocks.
fn hmac_states(key: &[u8]) -> (Sha256, Sha256) {
    let mut k_pad = [0u8; 64];
    if key.len() > 64 {
        k_pad[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        k_pad[..key.len()].copy_from_slice(key);
    }
    let state = |mask: u8| {
        let mut h = Sha256::new();
        h.update(k_pad.map(|b| b ^ mask));
        h
    };
    (state(0x36), state(0x5c))
}

fn hmac_sha256(states: &(Sha256, Sha256), msg: &[u8]) -> [u8; 32] {
    let mut inner = states.0.clone();
    inner.update(msg);
    let mut outer = states.1.clone();
    outer.update(inner.finalize());
    outer.finalize().into()
}

fn pbkdf2_hmac_sha256(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut salt_block = Vec::with_capacity(salt.len() + 4);
    salt_block.extend_from_slice(salt);
    salt_block.extend_from_slice(&1u32.to_be_bytes());
    let states = hmac_states(password);
    let mut u = hmac_sha256(&states, &salt_block);
    let mut out = u;
    for _ in 1..iterations {
        u = hmac_sha256(&states, &u);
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
        // Its hash is inside every copy of the app, where anyone can try passwords against it.
        if pw.chars().count() < 14 {
            println!("cargo:warning=TILVO_SU_ADMIN_PASSWORD is short. Use at least 14 characters.");
        }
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
