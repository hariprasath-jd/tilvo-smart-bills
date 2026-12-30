use crate::error::{PosError, PosResult};
use aes_gcm::aead::{Aead, AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use std::fs;
use std::path::{Path, PathBuf};

/// Authenticated encryption file header: magic (8) + random 96-bit nonce (12).
pub const ENC_MAGIC: &[u8; 8] = b"BPOSENC1";
pub const NONCE_LEN: usize = 12;
pub const KEY_LEN: usize = 32;

/// Encrypt plaintext bytes into `[ENC_MAGIC (8)][nonce (12)][ciphertext + 16-byte GCM tag]`.
pub fn encrypt_bytes(key: &[u8; KEY_LEN], plaintext: &[u8]) -> PosResult<Vec<u8>> {
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| PosError::Validation(format!("Invalid encryption key: {}", e)))?;
    let mut nonce_bytes = [0u8; NONCE_LEN];
    getrandom::getrandom(&mut nonce_bytes)
        .map_err(|e| PosError::Validation(format!("CSPRNG failed: {}", e)))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    // Encrypted inside the output buffer: a second copy of the whole database is a lot on a 32-bit PC.
    let header = ENC_MAGIC.len() + NONCE_LEN;
    let mut out = Vec::with_capacity(header + plaintext.len() + 16);
    out.extend_from_slice(ENC_MAGIC);
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(plaintext);
    let tag = cipher
        .encrypt_in_place_detached(nonce, b"", &mut out[header..])
        .map_err(|e| PosError::Validation(format!("Encryption failed: {}", e)))?;
    out.extend_from_slice(&tag);
    Ok(out)
}

/// Decrypt bytes created by `encrypt_bytes`. Verifies magic header and GCM auth tag.
pub fn decrypt_bytes(key: &[u8; KEY_LEN], blob: &[u8]) -> PosResult<Vec<u8>> {
    if blob.len() < ENC_MAGIC.len() + NONCE_LEN + 16 {
        return Err(PosError::Validation(
            "Encrypted database file is truncated or corrupted".into(),
        ));
    }
    if &blob[..ENC_MAGIC.len()] != ENC_MAGIC {
        return Err(PosError::Validation(
            "Encrypted database header mismatch (invalid format)".into(),
        ));
    }
    let nonce_start = ENC_MAGIC.len();
    let ct_start = nonce_start + NONCE_LEN;
    let nonce = Nonce::from_slice(&blob[nonce_start..ct_start]);
    let cipher = Aes256Gcm::new_from_slice(key)
        .map_err(|e| PosError::Validation(format!("Invalid encryption key: {}", e)))?;
    cipher.decrypt(nonce, &blob[ct_start..]).map_err(|_| {
        PosError::Forbidden(
            "Failed to decrypt database: wrong key, wrong Windows user account, or file tampered"
                .into(),
        )
    })
}

/// A backup that also opens with a password, so it is not lost with the computer that made it.
/// `[BK_MAGIC (8)][PBKDF2 rounds (4, LE)][salt (16)][backup key, wrapped by the password]
/// [backup key, wrapped by this computer's database key][encrypt_bytes(backup key, database)]`
pub const BK_MAGIC: &[u8; 8] = b"BPOSBAK1";
const BK_SALT_LEN: usize = 16;
const WRAPPED_KEY_LEN: usize = 8 + NONCE_LEN + KEY_LEN + 16;
/// Everything before the encrypted database.
pub const BACKUP_HEADER_LEN: usize = 8 + 4 + BK_SALT_LEN + 2 * WRAPPED_KEY_LEN;

pub struct OpenedBackup {
    pub plain: Vec<u8>,
    /// The header rewrapped for this computer, if the backup has a password.
    pub header: Option<Vec<u8>>,
}

pub fn is_backup_envelope(blob: &[u8]) -> bool {
    blob.len() > BACKUP_HEADER_LEN && blob.starts_with(BK_MAGIC)
}

fn password_key(password: &str, salt: &[u8], rounds: u32) -> [u8; KEY_LEN] {
    crate::security::pbkdf2_hmac_sha256(password.as_bytes(), salt, rounds)
}

fn unwrap_key(key: &[u8; KEY_LEN], wrapped: &[u8]) -> Option<[u8; KEY_LEN]> {
    decrypt_bytes(key, wrapped).ok()?.try_into().ok()
}

/// Makes a fresh backup key that opens with `password` or with this computer's database key.
pub fn new_backup_header(db_key: &[u8; KEY_LEN], password: &str) -> PosResult<Vec<u8>> {
    let mut random = [0u8; KEY_LEN + BK_SALT_LEN];
    getrandom::getrandom(&mut random).map_err(|e| PosError::Validation(format!("CSPRNG failed: {}", e)))?;
    let (backup_key, salt) = random.split_at(KEY_LEN);
    let rounds = crate::security::PBKDF2_ITERATIONS;
    let mut out = Vec::with_capacity(BACKUP_HEADER_LEN);
    out.extend_from_slice(BK_MAGIC);
    out.extend_from_slice(&rounds.to_le_bytes());
    out.extend_from_slice(salt);
    out.extend_from_slice(&encrypt_bytes(&password_key(password, salt, rounds), backup_key)?);
    out.extend_from_slice(&encrypt_bytes(db_key, backup_key)?);
    Ok(out)
}

pub fn encrypt_backup(db_key: &[u8; KEY_LEN], header: &[u8], plaintext: &[u8]) -> PosResult<Vec<u8>> {
    let backup_key = unwrap_key(db_key, &header[BACKUP_HEADER_LEN - WRAPPED_KEY_LEN..BACKUP_HEADER_LEN])
        .ok_or_else(|| PosError::Validation("The backup password must be set again on this computer".into()))?;
    let body = encrypt_bytes(&backup_key, plaintext)?;
    let mut out = Vec::with_capacity(BACKUP_HEADER_LEN + body.len());
    out.extend_from_slice(header);
    out.extend_from_slice(&body);
    Ok(out)
}

/// Opens a backup with this computer's key, or else with its backup password.
pub fn decrypt_backup(db_key: &[u8; KEY_LEN], blob: &[u8], password: Option<&str>) -> PosResult<OpenedBackup> {
    if !is_backup_envelope(blob) {
        let plain = decrypt_bytes(db_key, blob).map_err(|e| match e {
            PosError::Forbidden(_) => PosError::Validation(
                "This backup was made on another computer (or another Windows user) without a backup password, so it only opens there".into(),
            ),
            other => other,
        })?;
        return Ok(OpenedBackup { plain, header: None });
    }
    let (header, body) = blob.split_at(BACKUP_HEADER_LEN);
    let (by_password, by_computer) = header[12 + BK_SALT_LEN..].split_at(WRAPPED_KEY_LEN);
    if let Some(key) = unwrap_key(db_key, by_computer) {
        return Ok(OpenedBackup { plain: decrypt_bytes(&key, body)?, header: Some(header.to_vec()) });
    }
    let Some(password) = password else {
        return Err(PosError::Validation("This backup was made on another computer. Enter its backup password".into()));
    };
    let rounds = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if rounds == 0 || rounds > crate::security::MAX_PBKDF2_ITERATIONS {
        return Err(PosError::Validation("This backup file is damaged".into()));
    }
    let key = unwrap_key(&password_key(password, &header[12..12 + BK_SALT_LEN], rounds), by_password)
        .ok_or_else(|| PosError::Validation("The backup password is not correct".into()))?;
    let mut here = header[..BACKUP_HEADER_LEN - WRAPPED_KEY_LEN].to_vec();
    here.extend_from_slice(&encrypt_bytes(db_key, &key)?);
    Ok(OpenedBackup { plain: decrypt_bytes(&key, body)?, header: Some(here) })
}

/// Antivirus and indexing tools on Windows briefly lock files they are scanning.
fn rename_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    const ATTEMPTS: u32 = 10;
    let mut attempt = 1;
    loop {
        match fs::rename(from, to) {
            Err(e) if cfg!(windows) && attempt < ATTEMPTS && e.kind() == std::io::ErrorKind::PermissionDenied => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            // ERROR_SHARING_VIOLATION has no stable ErrorKind.
            Err(e) if cfg!(windows) && attempt < ATTEMPTS && e.raw_os_error() == Some(32) => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            other => return other,
        }
    }
}

/// Copy of the data file as it was before the latest save.
pub fn previous_copy_path(db_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.prev", db_path.to_string_lossy()))
}

/// The data file as it was before this version first changed its structure.
pub fn before_upgrade_path(db_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.before_upgrade", db_path.to_string_lossy()))
}

/// Keep the current file under its `.prev` name before it is replaced. This is a second name for
/// the same data, so it costs nothing and the live file is never missing. File systems without
/// hard links (FAT32) go without; daily backups still cover them.
pub fn keep_previous_copy(db_path: &Path) {
    if db_path.is_file() {
        let _ = second_name(db_path, &previous_copy_path(db_path));
    }
}

/// Like `keep_previous_copy`, but makes a full copy where hard links are not available.
pub fn keep_before_upgrade_copy(db_path: &Path) -> std::io::Result<()> {
    let to = before_upgrade_path(db_path);
    if second_name(db_path, &to).is_ok() {
        return Ok(());
    }
    fs::copy(db_path, &to).map(|_| ())
}

fn second_name(from: &Path, to: &Path) -> std::io::Result<()> {
    let next = PathBuf::from(format!("{}.next", to.to_string_lossy()));
    let _ = fs::remove_file(&next);
    fs::hard_link(from, &next)?;
    fs::rename(&next, to).map_err(|e| {
        let _ = fs::remove_file(&next);
        e
    })
}

/// Write bytes atomically (write unique temp file -> restrict permissions -> sync -> rename).
pub fn atomic_write(path: &Path, bytes: &[u8]) -> PosResult<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let nonce = crate::security::try_random_hex(4)
        .map_err(|e| PosError::Validation(format!("CSPRNG failed: {}", e)))?;
    let tmp = path.with_file_name(format!(".{}.{}.tmp", fname, nonce));
    let write_res = (|| -> PosResult<()> {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        // A save only counts once it is on the disk, so a failed flush is a failed save.
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = rename_with_retry(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    restrict_file_permissions(path);
    Ok(())
}

/// Resolve the path of the key file stored beside the encrypted DB.
pub fn key_file_path(db_path: &Path) -> PathBuf {
    let dir = db_path.parent().unwrap_or_else(|| Path::new("."));
    if cfg!(target_os = "windows") {
        dir.join(".dbkey.dpapi")
    } else {
        dir.join(".dbkey")
    }
}

/// The key already in use for `db_path`, or `None`. Never creates one.
pub fn load_existing_key(db_path: &Path) -> Option<[u8; KEY_LEN]> {
    let from_env = std::env::var("POS_DB_KEY").map_or(false, |v| !v.trim().is_empty());
    if from_env || key_file_path(db_path).is_file() {
        load_or_create_key(db_path).ok()
    } else {
        None
    }
}

/// Load the 256-bit database key (protected by Windows DPAPI on Windows 7 SP1+),
/// or generate and persist a fresh random 256-bit key if none exists yet.
/// Refuses to silently generate a new key when an encrypted database already exists.
/// Supports optional 64-hex-char `POS_DB_KEY` env override.
pub fn load_or_create_key(db_path: &Path) -> PosResult<[u8; KEY_LEN]> {
    if let Ok(hex_key) = std::env::var("POS_DB_KEY") {
        let trimmed = hex_key.trim();
        if !trimmed.is_empty() {
            let decoded = hex::decode(trimmed)
                .map_err(|_| PosError::Validation("POS_DB_KEY must be 64 hex characters".into()))?;
            if decoded.len() != KEY_LEN {
                return Err(PosError::Validation(
                    "POS_DB_KEY must decode to exactly 32 bytes (64 hex chars)".into(),
                ));
            }
            let mut key = [0u8; KEY_LEN];
            key.copy_from_slice(&decoded);
            return Ok(key);
        }
    }

    let kp = key_file_path(db_path);
    if kp.is_file() {
        let stored = fs::read(&kp)?;
        let raw = unprotect_key(&stored)?;
        if raw.len() != KEY_LEN {
            return Err(PosError::Validation("Stored database key has invalid length".into()));
        }
        let mut key = [0u8; KEY_LEN];
        key.copy_from_slice(&raw);
        return Ok(key);
    }

    if db_path.is_file() || previous_copy_path(db_path).is_file() {
        return Err(PosError::Forbidden(format!(
            "Encryption key file is missing ({}) for existing database {}. Restore the original key file or set POS_DB_KEY.",
            kp.display(),
            db_path.display()
        )));
    }

    let mut key = [0u8; KEY_LEN];
    getrandom::getrandom(&mut key)
        .map_err(|e| PosError::Validation(format!("CSPRNG failed: {}", e)))?;
    let protected = protect_key(&key)?;
    atomic_write(&kp, &protected)?;
    restrict_file_permissions(&kp);
    Ok(key)
}

#[cfg(target_os = "windows")]
mod dpapi {
    use crate::error::{PosError, PosResult};
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            p_data_in: *const DataBlob,
            sz_data_descr: *const u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;

        fn CryptUnprotectData(
            p_data_in: *const DataBlob,
            ppsz_data_descr: *mut *mut u16,
            p_optional_entropy: *const DataBlob,
            pv_reserved: *mut c_void,
            p_prompt_struct: *mut c_void,
            dw_flags: u32,
            p_data_out: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
    }

    pub fn protect(data: &[u8]) -> PosResult<Vec<u8>> {
        let len_u32 = u32::try_from(data.len())
            .map_err(|_| PosError::Validation("DPAPI payload exceeds 4 GB".into()))?;
        let mut input = DataBlob {
            cb_data: len_u32,
            pb_data: data.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &mut input,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pb_data.is_null() {
            return Err(PosError::Validation(
                "Windows DPAPI CryptProtectData failed".into(),
            ));
        }
        let slice = unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) };
        let res = slice.to_vec();
        unsafe { LocalFree(output.pb_data as *mut c_void) };
        Ok(res)
    }

    pub fn unprotect(data: &[u8]) -> PosResult<Vec<u8>> {
        let len_u32 = u32::try_from(data.len())
            .map_err(|_| PosError::Validation("DPAPI payload exceeds 4 GB".into()))?;
        let mut input = DataBlob {
            cb_data: len_u32,
            pb_data: data.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &mut input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.pb_data.is_null() {
            return Err(PosError::Forbidden(
                "Windows DPAPI CryptUnprotectData failed (wrong Windows user account or corrupted key)"
                    .into(),
            ));
        }
        let slice = unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) };
        let res = slice.to_vec();
        unsafe { LocalFree(output.pb_data as *mut c_void) };
        Ok(res)
    }
}

fn protect_key(key: &[u8]) -> PosResult<Vec<u8>> {
    #[cfg(target_os = "windows")]
    {
        return dpapi::protect(key);
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(key.to_vec())
    }
}

fn unprotect_key(stored: &[u8]) -> PosResult<Vec<u8>> {
    #[cfg(target_os = "windows")]
    {
        return dpapi::unprotect(stored);
    }
    #[cfg(not(target_os = "windows"))]
    {
        Ok(stored.to_vec())
    }
}

fn restrict_file_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

/// Overwrite a legacy plaintext file with zeros before deleting it during migration.
pub fn shred_legacy_file(path: &Path) {
    use std::io::Write;
    const MAX_SHRED_BYTES: u64 = 64 * 1024 * 1024;
    if let Ok(meta) = fs::metadata(path) {
        let len_u64 = meta.len();
        if len_u64 > 0 && len_u64 < MAX_SHRED_BYTES {
            let len = len_u64 as usize;
            let zeros = vec![0u8; len];
            if let Ok(mut f) = fs::OpenOptions::new().write(true).open(path) {
                let _ = f.write_all(&zeros);
                let _ = f.sync_all();
            }
        }
    }
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_256_gcm_roundtrip_and_tamper_detection() {
        let mut key = [0u8; KEY_LEN];
        getrandom::getrandom(&mut key).unwrap();
        let plain = b"SQLite format 3\0secret retail data";
        let mut enc = encrypt_bytes(&key, plain).unwrap();
        assert_eq!(&enc[..8], ENC_MAGIC);
        assert_ne!(&enc[..], plain);

        let dec = decrypt_bytes(&key, &enc).unwrap();
        assert_eq!(dec, plain);

        // Wrong key must fail
        let mut bad_key = key;
        bad_key[0] ^= 0xff;
        assert!(decrypt_bytes(&bad_key, &enc).is_err());

        // Single bit flip in ciphertext must fail GCM authentication
        let last = enc.len() - 1;
        enc[last] ^= 0x01;
        assert!(decrypt_bytes(&key, &enc).is_err());
    }
}
