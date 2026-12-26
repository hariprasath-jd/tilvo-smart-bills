use sha2::{Digest, Sha256};
use std::env;

const HASH_ITERATIONS: u32 = 25_000;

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

fn hash_password(password: &str) -> String {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf).expect("OS CSPRNG unavailable during build");
    let salt_hex = hex::encode(buf);
    let digest = stretch_hash(password, &salt_hex, HASH_ITERATIONS);
    format!("{}${}${}", HASH_ITERATIONS, salt_hex, digest)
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
