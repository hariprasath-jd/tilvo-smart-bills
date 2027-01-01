use crate::crypto;
use crate::datafile::{self, Damage, Tail};
use crate::db::{init_schema_and_seed, init_schema_and_seed_with_mode};
use crate::lockfile::DbLock;
use crate::error::{PosError, PosResult};
use crate::gst::{compute_quote, PricingLine};
use crate::models::*;
use crate::ramdb;
use crate::security::{hash_password, try_random_hex, verify_password};
use chrono::Local;
use rusqlite::{params, Connection, DatabaseName, OptionalExtension};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct ActivityRecord<'a> {
    user_id: Option<i64>,
    username: &'a str,
    role: &'a str,
    action: &'a str,
    entity_type: &'a str,
    entity_id: &'a str,
    details: &'a str,
}

type UserLoginRow = (i64, String, String, String, String, i64, String, String);
type ExistingCsvProductRow = (i64, String, String, String, String, i64, i32, f64, f64, i64);
type PaymentResolution = (String, i64, i64, i64, i64, i64, i64, i64, i64, String);

pub struct PosService {
    conn: Mutex<Connection>,
    db_path: String,
    enc_key: Option<[u8; crypto::KEY_LEN]>,
    demo_mode: bool,
    login_failures: Mutex<HashMap<String, (u32, Instant)>>,
    /// Held while a refund request is approved, so two clicks cannot pay it out twice.
    refund_review: Mutex<()>,
    /// Set when RAM can no longer be trusted to match the disk; see `lock`.
    stale: AtomicBool,
    /// Where the next save goes in the data file. `None` until the file has been written whole.
    tail: Mutex<Option<Tail>>,
    /// Keeps any other copy of the app away from this data file.
    upgraded: bool,
    _db_lock: Option<DbLock>,
}

/// A readable earlier copy of the data file, offered when the live one is damaged.
pub struct RecoveryCopy {
    pub path: PathBuf,
    /// Date and time of the newest bill in the copy, empty if it has none.
    pub last_bill_at: String,
    /// The live file itself, as far as it can still be read.
    pub from_live_file: bool,
}

/// Highest single amount accepted anywhere (Rs. 1,000 crore). Larger values are typing or barcode
/// scanning mistakes and could overflow report totals.
const MAX_AMOUNT_PAISE: i64 = 1_000_000_000_000;
const MAX_STOCK_QTY: f64 = 1_000_000_000.0;
/// Daily backups that are always kept, however old they look. Protects them from a wrong PC clock.
const MIN_DAILY_BACKUPS: usize = 7;
/// Rupees with Indian commas for messages and logs: 12345678 paise is "1,23,456.78".
fn rs(paise: i64) -> String {
    let rupees = (paise.unsigned_abs() / 100).to_string();
    let n = rupees.len();
    let mut out = String::from(if paise < 0 { "-" } else { "" });
    for (i, c) in rupees.chars().enumerate() {
        let left = n - i;
        if i > 0 && (left == 3 || (left > 3 && left % 2 == 1)) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{}.{:02}", out, paise.unsigned_abs() % 100)
}

const LOCK_WAIT: Duration = Duration::from_secs(5);

impl PosService {
    fn check_amount(paise: i64, label: &str) -> PosResult<()> {
        if paise > MAX_AMOUNT_PAISE {
            return Err(PosError::Validation(format!("{} is too large. Please check the amount", label)));
        }
        Ok(())
    }

    fn default_backup_dir(db_path: &Path) -> PathBuf {
        db_path.parent().map(|p| p.join("backups")).unwrap_or_else(|| PathBuf::from("backups"))
    }

    /// Earlier copies of the data file, newest first. Not checked for readability.
    fn earlier_copies(enc_path: &Path) -> Vec<PathBuf> {
        let mut found = vec![crypto::previous_copy_path(enc_path), crypto::before_upgrade_path(enc_path)];
        if let Ok(dir) = std::fs::read_dir(Self::default_backup_dir(enc_path)) {
            found.extend(dir.flatten().map(|e| e.path()).filter(|p| {
                p.file_name().map_or(false, |n| n.to_string_lossy().to_ascii_lowercase().ends_with(".db.enc"))
            }));
        }
        let mut dated: Vec<(std::time::SystemTime, PathBuf)> = found
            .into_iter()
            .filter(|p| p.is_file())
            .map(|p| (std::fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), p))
            .collect();
        dated.sort_by(|a, b| b.0.cmp(&a.0));
        dated.into_iter().map(|(_, p)| p).collect()
    }

    /// Finds the readable earlier copy with the newest bill. Changes nothing.
    pub fn find_recovery_copy<P: AsRef<Path>>(path: P) -> Option<RecoveryCopy> {
        let (enc_path, _) = Self::normalize_encrypted_path(path.as_ref());
        let key = crypto::load_existing_key(&enc_path)?;
        let mut best: Option<RecoveryCopy> = None;
        // Of copies with the same last bill the first wins: the second copy, which gets every save, then
        // what is left of the live file, then older ones.
        let second = crypto::previous_copy_path(&enc_path);
        let older = Self::earlier_copies(&enc_path).into_iter().filter(|p| *p != second);
        let copies = [second.clone(), enc_path.clone()].into_iter().filter(|p| p.is_file()).chain(older);
        for path in copies {
            let from_live_file = path == enc_path;
            let last_bill_at = (|| -> PosResult<String> {
                let store = if from_live_file {
                    datafile::load(&key, &path, None, Damage::KeepReadable)?.store
                } else {
                    datafile::open_own_backup(&key, &path)?
                };
                let conn = ramdb::connect(store)?;
                let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
                if !check.eq_ignore_ascii_case("ok") {
                    return Err(PosError::Validation(check));
                }
                Ok(conn.query_row("SELECT COALESCE(MAX(created_at), '') FROM sales", [], |r| r.get(0))?)
            })();
            if let Ok(last_bill_at) = last_bill_at {
                if best.as_ref().map_or(true, |b| last_bill_at > b.last_bill_at) {
                    best = Some(RecoveryCopy { path, last_bill_at, from_live_file });
                }
            }
        }
        best
    }

    /// Puts `copy` in place of a damaged data file. The damaged file is kept beside it.
    /// Returns the damaged file's new path, or `None` if the live file was missing.
    pub fn recover_from_copy<P: AsRef<Path>>(path: P, copy: &RecoveryCopy) -> PosResult<Option<PathBuf>> {
        let (enc_path, _) = Self::normalize_encrypted_path(path.as_ref());
        let _lock = DbLock::acquire(&enc_path, LOCK_WAIT)?;
        // The live file must be in this app's own format; other copies are taken over as they are.
        let readable = if copy.from_live_file || datafile::has_backup_header(&copy.path)? {
            let key = crypto::load_or_create_key(&enc_path)?;
            let store = if copy.from_live_file {
                datafile::load(&key, &enc_path, None, Damage::KeepReadable)?.store
            } else {
                datafile::open_own_backup(&key, &copy.path)?
            };
            Some((key, store))
        } else {
            None
        };
        let damaged = if enc_path.is_file() {
            let kept = PathBuf::from(format!(
                "{}.damaged_{}",
                enc_path.to_string_lossy(),
                Local::now().format("%Y%m%d_%H%M%S")
            ));
            std::fs::copy(&enc_path, &kept)?;
            Some(kept)
        } else {
            None
        };
        match readable {
            Some((key, store)) => {
                datafile::write_whole(&key, &enc_path, &store)?;
            }
            None => crypto::atomic_write_with(&enc_path, |f| {
                std::io::copy(&mut std::fs::File::open(&copy.path)?, f)?;
                Ok(())
            })?,
        }
        Ok(damaged)
    }

    fn normalize_encrypted_path(path: &Path) -> (PathBuf, Option<PathBuf>) {
        let s = path.to_string_lossy();
        if s.ends_with(".enc") {
            let legacy = s.strip_suffix(".enc").map(PathBuf::from);
            (path.to_path_buf(), legacy)
        } else {
            (PathBuf::from(format!("{}.enc", s)), Some(path.to_path_buf()))
        }
    }

    /// Brings a loaded database up to this version. Fails, leaving the file on the disk as it was,
    /// if any of the shop's records went missing or its money totals changed on the way.
    fn upgrade_schema(conn: &Connection, seed_demo: bool) -> PosResult<()> {
        let before = crate::db::record_counts(conn)?;
        let totals = crate::db::money_totals(conn)?;
        init_schema_and_seed_with_mode(conn, seed_demo)?;
        crate::db::compact_if_wasteful(conn);
        let after: HashMap<_, _> = crate::db::record_counts(conn)?.into_iter().collect();
        for (table, rows) in before {
            let now = after.get(table).copied().unwrap_or(0);
            if now < rows {
                return Err(PosError::Validation(format!(
                    "Update stopped to protect your data: '{}' had {} rows and now has {}. Nothing was changed on the disk.",
                    table, rows, now
                )));
            }
        }
        if totals != crate::db::money_totals(conn)? {
            return Err(PosError::Validation(
                "Update stopped to protect your data: the bill or payment totals changed. Nothing was changed on the disk.".into(),
            ));
        }
        Ok(())
    }

    /// Open (or create) the AES-256-GCM encrypted SQLite database.
    /// Uses clean retail mode by default; seeds demo data only when compiled with `--features demo`.
    pub fn open<P: AsRef<Path>>(path: P) -> PosResult<Self> {
        Self::open_with_mode(path, cfg!(feature = "demo"))
    }

    /// Open (or create) the AES-256-GCM encrypted SQLite database with explicit mode selection.
    /// The database is decrypted strictly in RAM - zero plaintext SQLite files touch disk.
    /// If a legacy unencrypted `.db` exists, checkpoints its WAL, migrates to `.db.enc`, and shreds.
    pub fn open_with_mode<P: AsRef<Path>>(path: P, seed_demo: bool) -> PosResult<Self> {
        let (enc_path, legacy_path_opt) = Self::normalize_encrypted_path(path.as_ref());
        if let Some(parent) = enc_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let db_lock = DbLock::acquire(&enc_path, LOCK_WAIT)?;
        // Never start an empty shop when this one's data file has gone missing.
        if !enc_path.is_file()
            && !legacy_path_opt.as_ref().map_or(false, |p| p.is_file())
            && !Self::earlier_copies(&enc_path).is_empty()
        {
            return Err(PosError::DataFileDamaged(format!("{} is missing", enc_path.display())));
        }
        let key = crypto::load_or_create_key(&enc_path)?;
        if let (Some(dir), Some(name)) = (enc_path.parent(), enc_path.file_name()) {
            crypto::remove_leftovers(dir, &name.to_string_lossy(), Duration::ZERO);
        }

        let mut migrated_legacy = None;
        let mut upgraded = false;
        let mut tail = None;
        let conn = if enc_path.is_file() {
            let loaded = datafile::load(&key, &enc_path, None, Damage::Refuse)?;
            tail = loaded.tail;
            let conn = ramdb::connect(loaded.store)?;
            upgraded = crate::db::needs_upgrade(&conn);
            if upgraded {
                crypto::keep_before_upgrade_copy(&enc_path)?;
                // That copy may share its data with the live file, so the live one must not be added to.
                tail = None;
            }
            Self::upgrade_schema(&conn, seed_demo)?;
            conn
        } else if let Some(ref legacy_path) = legacy_path_opt {
            if legacy_path.is_file() {
                // Checkpoint legacy WAL journal so zero committed transactions are lost on migration.
                let plain = match Connection::open(legacy_path) {
                    Ok(legacy_conn) => {
                        let _ = legacy_conn.execute_batch("PRAGMA busy_timeout = 5000; PRAGMA wal_checkpoint(FULL);");
                        let serialized = legacy_conn.serialize(DatabaseName::Main)?;
                        serialized.to_vec()
                    }
                    Err(_) => std::fs::read(legacy_path)?,
                };
                let mut store = ramdb::Store::default();
                if !store.write(0, &plain) {
                    return Err(PosError::Validation("Not enough memory to open the database".into()));
                }
                let conn = ramdb::connect(store)?;
                Self::upgrade_schema(&conn, seed_demo)?;
                migrated_legacy = Some(legacy_path.clone());
                conn
            } else {
                let conn = ramdb::connect(ramdb::Store::default())?;
                init_schema_and_seed_with_mode(&conn, seed_demo)?;
                conn
            }
        } else {
            let conn = ramdb::connect(ramdb::Store::default())?;
            init_schema_and_seed_with_mode(&conn, seed_demo)?;
            conn
        };

        let svc = Self {
            conn: Mutex::new(conn),
            db_path: enc_path.to_string_lossy().to_string(),
            enc_key: Some(key),
            demo_mode: seed_demo,
            login_failures: Mutex::new(HashMap::new()),
            refund_review: Mutex::new(()),
            stale: AtomicBool::new(false),
            tail: Mutex::new(tail),
            upgraded,
            _db_lock: Some(db_lock),
        };
        {
            let mut guard = svc.lock();
            svc.persist_or_reload(&mut guard)?;
        }
        if let Some(legacy_path) = migrated_legacy {
            datafile::load(&key, &enc_path, None, Damage::Refuse)?;
            crypto::shred_legacy_file(&legacy_path);
            let wal = PathBuf::from(format!("{}-wal", legacy_path.to_string_lossy()));
            let shm = PathBuf::from(format!("{}-shm", legacy_path.to_string_lossy()));
            if wal.is_file() {
                crypto::shred_legacy_file(&wal);
            }
            if shm.is_file() {
                crypto::shred_legacy_file(&shm);
            }
        }
        Ok(svc)
    }

    /// Create an unencrypted in-memory instance using the crate's compiled mode.
    pub fn open_in_memory() -> PosResult<Self> {
        let conn = Connection::open_in_memory()?;
        init_schema_and_seed(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            db_path: ":memory:".to_string(),
            enc_key: None,
            demo_mode: cfg!(feature = "demo"),
            login_failures: Mutex::new(HashMap::new()),
            refund_review: Mutex::new(()),
            stale: AtomicBool::new(false),
            tail: Mutex::new(None),
            upgraded: false,
            _db_lock: None,
        })
    }

    /// Create a clean retail in-memory instance with zero pre-loaded products, customers, or users.
    pub fn open_in_memory_clean() -> PosResult<Self> {
        let conn = Connection::open_in_memory()?;
        init_schema_and_seed_with_mode(&conn, false)?;
        Ok(Self {
            conn: Mutex::new(conn),
            db_path: ":memory:".to_string(),
            enc_key: None,
            demo_mode: false,
            login_failures: Mutex::new(HashMap::new()),
            refund_review: Mutex::new(()),
            stale: AtomicBool::new(false),
            tail: Mutex::new(None),
            upgraded: false,
            _db_lock: None,
        })
    }

    /// Create a seeded demo in-memory instance (used for demo builds and tests).
    pub fn open_in_memory_demo() -> PosResult<Self> {
        let conn = Connection::open_in_memory()?;
        init_schema_and_seed_with_mode(&conn, true)?;
        Ok(Self {
            conn: Mutex::new(conn),
            db_path: ":memory:".to_string(),
            enc_key: None,
            demo_mode: true,
            login_failures: Mutex::new(HashMap::new()),
            refund_review: Mutex::new(()),
            stale: AtomicBool::new(false),
            tail: Mutex::new(None),
            upgraded: false,
            _db_lock: None,
        })
    }

    /// The copy kept of the old data file, if this start upgraded it from an older app version.
    pub fn upgraded_from_copy(&self) -> Option<PathBuf> {
        self.upgraded.then(|| crypto::before_upgrade_path(Path::new(&self.db_path)))
    }

    pub fn is_demo(&self) -> bool {
        self.demo_mode
    }

    /// Returns true on a clean retail install before the owner completes initial setup.
    pub fn needs_setup(&self) -> PosResult<bool> {
        let conn = self.lock();
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM users WHERE role != 'superadmin'",
            [],
            |r| r.get(0),
        )?;
        Ok(count == 0)
    }

    /// The last character of a GSTIN is worked out from the 14 before it, which catches typing slips.
    fn gstin_check_char(first_14: &str) -> char {
        const DIGITS: &[u8; 36] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let sum: usize = first_14
            .bytes()
            .enumerate()
            .map(|(i, c)| {
                let v = DIGITS.iter().position(|d| *d == c).unwrap_or(0) * (1 + i % 2);
                v / 36 + v % 36
            })
            .sum();
        DIGITS[(36 - sum % 36) % 36] as char
    }

    fn stored_gstin(conn: &Connection, table: &'static str, id: Option<i64>) -> PosResult<String> {
        let Some(id) = id else { return Ok(String::new()) };
        Ok(conn
            .query_row(&format!("SELECT gstin FROM {} WHERE id = ?1", table), params![id], |r| r.get(0))
            .optional()?
            .unwrap_or_default())
    }

    /// `stored` is the value already on record: it is accepted as it is, so an older entry never
    /// blocks an unrelated edit.
    fn validate_gstin(raw: &str, stored: &str) -> PosResult<String> {
        let g = raw.trim().to_uppercase();
        if g.is_empty() || g == stored {
            return Ok(g);
        }
        let shape: String = g
            .chars()
            .map(|c| if c.is_ascii_digit() { '9' } else if c.is_ascii_uppercase() { 'A' } else { '?' })
            .collect();
        if g.len() != 15 || shape.contains('?') {
            return Err(PosError::Validation(
                "GSTIN must be exactly 15 letters and digits (or leave blank)".into(),
            ));
        }
        // Embassies, UN bodies and foreign online sellers have a number of another shape.
        if shape.starts_with("9999AAA99999") {
            return Ok(g);
        }
        let usual = shape.starts_with("99AAAA") && shape[7..].starts_with("9999A") && &shape[13..14] == "A";
        if !usual || !g.ends_with(Self::gstin_check_char(&g[..14])) {
            return Err(PosError::Validation(
                "This GSTIN is not valid. Please check each letter and digit (or leave blank)".into(),
            ));
        }
        Ok(g)
    }

    fn validate_state_code(raw: &str) -> PosResult<String> {
        let s = raw.trim().to_string();
        if s.is_empty() {
            return Ok(s);
        }
        if s.len() != 2 || !s.chars().all(|c| c.is_ascii_digit()) {
            return Err(PosError::Validation(
                "State code must be 2 digits (e.g. 29, 27, 07) or left blank".into(),
            ));
        }
        let code: u32 = s.parse().unwrap_or(0);
        let valid = (1..=38).contains(&code) || code == 96 || code == 97 || code == 99;
        if !valid {
            return Err(PosError::Validation(
                "Invalid Indian GST state code (use 01-38, 96, 97, or 99)".into(),
            ));
        }
        Ok(s)
    }

    fn validate_gstin_state_match(gstin: &str, state_code: &str) -> PosResult<()> {
        if !gstin.is_empty() && !state_code.is_empty() && &gstin[..2] != state_code {
            return Err(PosError::Validation(format!(
                "GSTIN state prefix ({}) does not match state code ({})",
                &gstin[..2],
                state_code
            )));
        }
        Ok(())
    }

    fn validate_invoice_prefix(raw: &str) -> PosResult<String> {
        let trimmed = raw.trim().to_uppercase();
        if trimmed.is_empty() {
            return Ok("INV".to_string());
        }
        if trimmed.len() > 7 {
            return Err(PosError::Validation(
                "Invoice prefix cannot exceed 7 characters (GST 16-char invoice number limit)".into(),
            ));
        }
        if !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '/')
        {
            return Err(PosError::Validation(
                "Invoice prefix can only contain letters, digits, '-' and '/'".into(),
            ));
        }
        Ok(trimmed)
    }

    fn escape_like(s: &str) -> String {
        s.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    }

    fn validate_iso_date(raw: &str) -> PosResult<String> {
        let s = raw.trim();
        if chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_err() {
            return Err(PosError::Validation(
                "Date must use YYYY-MM-DD format".into(),
            ));
        }
        Ok(s.to_string())
    }

    fn validate_date_range(from: Option<&str>, to: Option<&str>) -> PosResult<(Option<String>, Option<String>)> {
        let f = match from.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(s) => Some(Self::validate_iso_date(s)?),
            None => None,
        };
        let t = match to.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(s) => Some(Self::validate_iso_date(s)?),
            None => None,
        };
        if let (Some(ref fs), Some(ref ts)) = (&f, &t) {
            if fs > ts {
                return Err(PosError::Validation(
                    "Start date cannot be after end date".into(),
                ));
            }
        }
        Ok((f, t))
    }

    /// One-time initial setup for a clean retail install (rejected once any non-superadmin user exists).
    pub fn setup_store(&self, req: InitialSetupRequest) -> PosResult<LoginResponse> {
        let store_name = req.store_name.trim().to_string();
        if store_name.is_empty() {
            return Err(PosError::Validation("Store name is required".into()));
        }
        let gstin = Self::validate_gstin(&req.gstin, "")?;
        let state_code = Self::validate_state_code(&req.state_code)?;
        Self::validate_gstin_state_match(&gstin, &state_code)?;
        let username = req.admin_username.trim().to_string();
        let display_name = req.admin_display_name.trim().to_string();
        if username.len() < 3 {
            return Err(PosError::Validation(
                "Admin username must be at least 3 characters".into(),
            ));
        }
        if display_name.is_empty() {
            return Err(PosError::Validation(
                "Admin display name is required".into(),
            ));
        }
        if req.admin_password.trim().is_empty() || req.admin_password.len() < 6 {
            return Err(PosError::Validation(
                "Admin password must be at least 6 characters".into(),
            ));
        }
        let prefix = Self::validate_invoice_prefix(&req.invoice_prefix)?;
        // Hash outside the DB mutex so PBKDF2 never blocks other requests.
        let pw_hash = hash_password(&req.admin_password);

        let mut conn = self.lock();
        let existing: i64 = conn.query_row(
            "SELECT COUNT(*) FROM users WHERE role != 'superadmin'",
            [],
            |r| r.get(0),
        )?;
        if existing > 0 {
            return Err(PosError::Conflict(
                "Store setup is already completed".into(),
            ));
        }
        let dup_uname: i64 = conn.query_row(
            "SELECT COUNT(*) FROM users WHERE username = ?1",
            params![username],
            |r| r.get(0),
        )?;
        if dup_uname > 0 {
            return Err(PosError::Conflict(
                "That username is reserved; please choose another".into(),
            ));
        }

        let mut settings = StoreSettings::default_clean_retail();
        let backup_password = req.backup_password.trim().to_string();
        Self::check_new_backup_password(&backup_password, true)?;
        let backup_header = self.new_backup_header(&backup_password)?;
        settings.store_name = store_name;
        settings.store_phone = req.store_phone.trim().to_string();
        settings.store_address = req.store_address.trim().to_string();
        settings.gstin = gstin;
        settings.state_code = state_code;
        settings.state_name = req.state_name.trim().to_string();
        settings.invoice_prefix = prefix;

        let now = Self::now_str();
        let token = crate::security::try_random_hex(24)
            .map_err(|e| PosError::Validation(format!("CSPRNG failed: {}", e)))?;
        let tx = conn.unchecked_transaction()?;
        {
            let mut stmt =
                tx.prepare("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")?;
            for (k, v) in settings.to_map() {
                stmt.execute(params![k, v])?;
            }
        }
        tx.execute(
            "INSERT INTO users (username, display_name, password_hash, role, active, font_size, created_at)
             VALUES (?1, ?2, ?3, 'admin', 1, 'normal', ?4)",
            params![username, display_name, pw_hash, now],
        )?;
        let user_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO sessions (token, user_id, created_at) VALUES (?1, ?2, ?3)",
            params![token, user_id, now],
        )?;
        if let Some(header) = backup_header {
            Self::store_backup_header(&tx, &header)?;
        }
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;

        Ok(LoginResponse {
            token,
            user: User {
                id: user_id,
                username,
                display_name,
                role: UserRole::Admin,
                active: true,
                font_size: "normal".to_string(),
                created_at: now,
            },
            settings,
        })
    }

    /// Saves what changed since the last save, encrypted with AES-256-GCM. A new or restored database is
    /// written whole, and so is one whose file has grown much larger than the data in it.
    fn persist(&self, conn: &Connection) -> PosResult<()> {
        let Some(ref key) = self.enc_key else {
            return Ok(());
        };
        self.refuse_if_stale()?;
        let shared = Self::ram_store(conn)?;
        let mut store = ramdb::guard(&shared);
        let mut tail = self.tail.lock().unwrap_or_else(|e| e.into_inner());
        let path = Path::new(&self.db_path);
        let mut saved = false;
        if store.synced {
            if let Some(t) = tail.as_mut() {
                saved = !store.has_changes() || datafile::add_changes(key, path, &store, t)?;
            }
        }
        if !saved {
            *tail = Some(datafile::write_whole(key, path, &store)?);
        }
        store.mark_saved();
        // The save is done. What follows only keeps the files tidy.
        if let Some(t) = tail.as_mut() {
            if t.wants_rewrite() {
                match datafile::write_whole(key, path, &store) {
                    Ok(new) => *t = new,
                    Err(_) => t.postpone_rewrite(),
                }
            }
            if !t.copy_ok() {
                datafile::renew_copy(path, t);
            }
        }
        Ok(())
    }

    fn ram_store(conn: &Connection) -> PosResult<std::sync::Arc<Mutex<ramdb::Store>>> {
        ramdb::store_of(conn).ok_or_else(|| PosError::Validation("The database is not open".into()))
    }

    /// Persist encrypted DB to disk; on write failure, reload the intact on-disk DB into RAM
    /// so in-memory state can never silently diverge from disk (zero phantom commits).
    fn persist_or_reload(&self, conn: &mut Connection) -> PosResult<()> {
        self.persist(conn).map_err(|e| {
            self.reload_from_disk(conn);
            e
        })
    }

    /// Replaces RAM with what is on the disk. If the disk cannot be read either, RAM is emptied so
    /// that every request fails and nothing unsaved is shown or written; `lock` keeps retrying.
    fn reload_from_disk(&self, conn: &mut Connection) {
        let Some(ref key) = self.enc_key else {
            return;
        };
        let mut tail = self.tail.lock().unwrap_or_else(|e| e.into_inner());
        // Nothing after the last good save: a failed one may have left something there.
        let limit = tail.as_ref().map(|t| t.end());
        let loaded = datafile::load(key, Path::new(&self.db_path), limit, Damage::Refuse)
            .and_then(|l| Ok((ramdb::connect(l.store)?, l.tail)));
        match loaded {
            Ok((disk_conn, disk_tail)) => {
                *conn = disk_conn;
                *tail = disk_tail;
                self.stale.store(false, Ordering::Release);
            }
            Err(_) => {
                self.stale.store(true, Ordering::Release);
                if let Ok(empty) = Connection::open_in_memory() {
                    *conn = empty;
                }
            }
        }
    }

    /// An emptied database must never be saved or backed up over real data.
    fn refuse_if_stale(&self) -> PosResult<()> {
        if self.stale.load(Ordering::Acquire) {
            return Err(PosError::Io(std::io::Error::new(
                std::io::ErrorKind::Other,
                "the data file could not be re-read after a failed save",
            )));
        }
        Ok(())
    }

    pub fn db_path(&self) -> &str {
        &self.db_path
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        let mut guard = match self.conn.lock() {
            Ok(g) => g,
            Err(poisoned) => {
                // A request crashed part-way. Go back to the last saved state.
                self.conn.clear_poison();
                let mut g = poisoned.into_inner();
                self.reload_from_disk(&mut g);
                g
            }
        };
        if self.stale.load(Ordering::Acquire) {
            self.reload_from_disk(&mut guard);
        }
        guard
    }

    fn now_str() -> String {
        Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
    }

    fn today_str() -> String {
        Local::now().format("%Y-%m-%d").to_string()
    }

    fn require_user(conn: &Connection, token: &str) -> PosResult<User> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(PosError::Unauthorized);
        }
        let row: Option<(User, String)> = conn
            .query_row(
                "SELECT u.id, u.username, u.display_name, u.role, u.active, COALESCE(u.font_size, 'normal'), u.created_at, s.created_at
                 FROM sessions s
                 JOIN users u ON u.id = s.user_id
                 WHERE s.token = ?1 AND u.active = 1",
                params![trimmed],
                |r| {
                    Ok((
                        User {
                            id: r.get(0)?,
                            username: r.get(1)?,
                            display_name: r.get(2)?,
                            role: UserRole::from_db(&r.get::<_, String>(3)?),
                            active: r.get::<_, i64>(4)? != 0,
                            font_size: normalize_font_size(&r.get::<_, String>(5)?),
                            created_at: r.get(6)?,
                        },
                        r.get::<_, String>(7)?,
                    ))
                },
            )
            .optional()?;
        let Some((user, created_at)) = row else {
            return Err(PosError::Unauthorized);
        };
        let mut row_expired = false;
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(&created_at, "%Y-%m-%d %H:%M:%S") {
            let age_secs = (Local::now().naive_local() - dt).num_seconds();
            if age_secs > 30 * 24 * 3600 {
                row_expired = true;
            }
        } else {
            row_expired = true;
        }
        if row_expired {
            let _ = conn.execute("DELETE FROM sessions WHERE token = ?1", params![trimmed]);
            return Err(PosError::Unauthorized);
        }
        Ok(user)
    }

    fn require_admin(conn: &Connection, token: &str) -> PosResult<User> {
        let user = Self::require_user(conn, token)?;
        if !user.role.is_admin_or_above() {
            return Err(PosError::Forbidden(
                "Administrator access required".to_string(),
            ));
        }
        Ok(user)
    }

    fn require_super_admin(conn: &Connection, token: &str) -> PosResult<User> {
        let user = Self::require_user(conn, token)?;
        if !user.role.is_super_admin() {
            return Err(PosError::Forbidden(
                "Super Admin access required".to_string(),
            ));
        }
        Ok(user)
    }

    pub fn require_super_admin_token(&self, token: &str) -> PosResult<User> {
        let conn = self.lock();
        Self::require_super_admin(&conn, token)
    }

    fn load_settings(conn: &Connection) -> PosResult<StoreSettings> {
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut map = HashMap::new();
        for row in rows {
            let (k, v) = row?;
            map.insert(k, v);
        }
        Ok(StoreSettings::from_map(&map))
    }

    // -------------------------------------------------------------------------
    // Activity Logging Helper
    // -------------------------------------------------------------------------

    fn log_activity_rec(conn: &Connection, rec: ActivityRecord<'_>) {
        let now = Self::now_str();
        let details_trim: String = rec.details.chars().take(600).collect();
        let _ = conn.execute(
            "INSERT INTO activity_logs (user_id, username, role, action, entity_type, entity_id, details, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                rec.user_id,
                rec.username,
                rec.role,
                rec.action,
                rec.entity_type,
                rec.entity_id,
                details_trim,
                now
            ],
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn log_activity(
        conn: &Connection,
        user_id: Option<i64>,
        username: &str,
        role: &str,
        action: &str,
        entity_type: &str,
        entity_id: &str,
        details: &str,
    ) {
        Self::log_activity_rec(
            conn,
            ActivityRecord {
                user_id,
                username,
                role,
                action,
                entity_type,
                entity_id,
                details,
            },
        );
    }

    // -------------------------------------------------------------------------
    // Login Backoff Helpers (bounded to 1024 entries)
    // -------------------------------------------------------------------------

    fn check_login_backoff(&self, uname_lower: &str) -> PosResult<()> {
        let map = self.login_failures.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&(fails, last)) = map.get(uname_lower) {
            if fails >= 5 {
                let wait_secs = (1u64 << (fails - 5).min(6)).min(60);
                let elapsed = last.elapsed();
                if elapsed < Duration::from_secs(wait_secs) {
                    let remain = Duration::from_secs(wait_secs) - elapsed;
                    return Err(PosError::Validation(format!(
                        "Too many wrong passwords. Please wait {} second(s) and try again.",
                        remain.as_secs().max(1)
                    )));
                }
            }
        }
        Ok(())
    }

    fn record_login_failure(&self, uname_lower: &str) {
        let mut map = self.login_failures.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= 1024 && !map.contains_key(uname_lower) {
            map.retain(|_, (_, t)| t.elapsed() < Duration::from_secs(300));
            if map.len() >= 1024 {
                map.clear();
            }
        }
        let entry = map.entry(uname_lower.to_string()).or_insert((0, Instant::now()));
        if entry.1.elapsed() > Duration::from_secs(300) {
            entry.0 = 0;
        }
        entry.0 = entry.0.saturating_add(1);
        entry.1 = Instant::now();
    }

    fn clear_login_failure(&self, uname_lower: &str) {
        let mut map = self.login_failures.lock().unwrap_or_else(|e| e.into_inner());
        map.remove(uname_lower);
    }

    /// Checks the password of someone who is already signed in, with the same waiting time after
    /// repeated wrong tries as signing in has.
    fn confirm_password(&self, user: &User, stored_hash: &str, password: &str, wrong: &str) -> PosResult<()> {
        let key = format!("confirm:{}", user.username.to_ascii_lowercase());
        self.check_login_backoff(&key)?;
        if verify_password(password, stored_hash) {
            self.clear_login_failure(&key);
            return Ok(());
        }
        self.record_login_failure(&key);
        let mut conn = self.lock();
        Self::log_activity(
            &conn,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "PASSWORD_WRONG",
            "user",
            &user.id.to_string(),
            "Wrong password entered to confirm an action",
        );
        let _ = self.persist_or_reload(&mut conn);
        Err(PosError::Validation(wrong.into()))
    }

    fn password_hash_of(conn: &Connection, user: &User) -> PosResult<String> {
        Ok(conn.query_row("SELECT password_hash FROM users WHERE id = ?1", params![user.id], |r| r.get(0))?)
    }

    // -------------------------------------------------------------------------
    // Authentication & Users
    // -------------------------------------------------------------------------

    /// Any signed-in person can replace their own password. Their other sign-ins end.
    pub fn change_my_password(&self, token: &str, current: &str, new_password: &str) -> PosResult<()> {
        if new_password.trim().is_empty() || new_password.len() < 6 {
            return Err(PosError::Validation("New password must be at least 6 characters".into()));
        }
        if new_password == current {
            return Err(PosError::Validation("The new password must be different from the current one".into()));
        }
        let (user, stored) = {
            let conn = self.lock();
            let user = Self::require_user(&conn, token)?;
            let stored = Self::password_hash_of(&conn, &user)?;
            (user, stored)
        };
        self.confirm_password(&user, &stored, current, "Your current password is not correct")?;
        let new_hash = hash_password(new_password);

        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        tx.execute("UPDATE users SET password_hash = ?1 WHERE id = ?2", params![new_hash, user.id])?;
        tx.execute("DELETE FROM sessions WHERE user_id = ?1 AND token != ?2", params![user.id, token.trim()])?;
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "PASSWORD_CHANGE",
            "user",
            &user.id.to_string(),
            "Changed own password",
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)
    }

    pub fn login(&self, username: &str, password: &str) -> PosResult<LoginResponse> {
        let uname_trim = username.trim().to_string();
        let uname_key = uname_trim.to_ascii_lowercase();
        self.check_login_backoff(&uname_key)?;

        // Phase 1: fetch user row quickly and release DB mutex before slow PBKDF2 work.
        let row: Option<UserLoginRow> = {
            let conn = self.lock();
            conn.query_row(
                "SELECT id, username, display_name, password_hash, role, active, COALESCE(font_size, 'normal'), created_at
                 FROM users WHERE username = ?1",
                params![uname_trim],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()?
        };

        let Some((id, uname, display_name, pw_hash, role, active, font_size, created_at)) = row
        else {
            crate::security::verify_dummy(password);
            self.record_login_failure(&uname_key);
            let mut conn = self.lock();
            Self::log_activity(
                &conn,
                None,
                &uname_trim,
                "unknown",
                "LOGIN_FAILED",
                "user",
                "",
                "Failed sign-in (unknown username)",
            );
            let _ = self.persist_or_reload(&mut conn);
            return Err(PosError::Validation(
                "Invalid username or password".to_string(),
            ));
        };
        let pw_ok = verify_password(password, &pw_hash);
        if !pw_ok || active == 0 {
            self.record_login_failure(&uname_key);
            let mut conn = self.lock();
            Self::log_activity(
                &conn,
                Some(id),
                &uname,
                &role,
                "LOGIN_FAILED",
                "user",
                &id.to_string(),
                if active == 0 {
                    "Failed sign-in (account inactive)"
                } else {
                    "Failed sign-in (wrong password)"
                },
            );
            let _ = self.persist_or_reload(&mut conn);
            return Err(PosError::Validation(
                "Invalid username or password".to_string(),
            ));
        }
        self.clear_login_failure(&uname_key);

        let rehashed = if crate::security::needs_rehash(&pw_hash) {
            Some(hash_password(password))
        } else {
            None
        };
        let token = crate::security::try_random_hex(24)
            .map_err(|e| PosError::Validation(format!("CSPRNG failed: {}", e)))?;

        // Phase 2: commit session & login activity log atomically.
        let mut conn = self.lock();
        let tx = conn.unchecked_transaction()?;
        if let Some(new_hash) = rehashed {
            tx.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                params![new_hash, id],
            )?;
        }
        let now = Self::now_str();
        tx.execute(
            "INSERT INTO sessions (token, user_id, created_at) VALUES (?1, ?2, ?3)",
            params![token, id, now],
        )?;
        let role_enum = UserRole::from_db(&role);
        Self::log_activity(
            &tx,
            Some(id),
            &uname,
            role_enum.as_str(),
            "LOGIN",
            "user",
            &id.to_string(),
            &format!("Signed in as {} ({})", uname, role_enum.as_str()),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        let settings = Self::load_settings(&conn)?;
        Ok(LoginResponse {
            token,
            user: User {
                id,
                username: uname,
                display_name,
                role: role_enum,
                active: true,
                font_size: normalize_font_size(&font_size),
                created_at,
            },
            settings,
        })
    }

    pub fn logout(&self, token: &str) -> PosResult<()> {
        let mut conn = self.lock();
        if let Ok(u) = Self::require_user(&conn, token) {
            Self::log_activity(
                &conn,
                Some(u.id),
                &u.username,
                u.role.as_str(),
                "LOGOUT",
                "user",
                &u.id.to_string(),
                &format!("Signed out ({})", u.username),
            );
        }
        conn.execute("DELETE FROM sessions WHERE token = ?1", params![token.trim()])?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    pub fn get_session(&self, token: &str) -> PosResult<(User, StoreSettings)> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        Ok((user, settings))
    }

    pub fn set_my_font_size(&self, token: &str, font_size: &str) -> PosResult<User> {
        let mut conn = self.lock();
        let mut user = Self::require_user(&conn, token)?;
        let normalized = normalize_font_size(font_size);
        conn.execute(
            "UPDATE users SET font_size = ?1 WHERE id = ?2",
            params![normalized, user.id],
        )?;
        self.persist_or_reload(&mut conn)?;
        user.font_size = normalized;
        Ok(user)
    }

    pub fn list_users(&self, token: &str) -> PosResult<Vec<User>> {
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT id, username, display_name, role, active, COALESCE(font_size, 'normal'), created_at FROM users ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(User {
                id: r.get(0)?,
                username: r.get(1)?,
                display_name: r.get(2)?,
                role: UserRole::from_db(&r.get::<_, String>(3)?),
                active: r.get::<_, i64>(4)? != 0,
                font_size: normalize_font_size(&r.get::<_, String>(5)?),
                created_at: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn create_user(&self, token: &str, req: CreateUserRequest) -> PosResult<User> {
        let username = req.username.trim().to_string();
        let display_name = req.display_name.trim().to_string();
        if username.len() < 3 {
            return Err(PosError::Validation(
                "Username must be at least 3 characters".into(),
            ));
        }
        if req.password.trim().is_empty() || req.password.len() < 6 {
            return Err(PosError::Validation(
                "Password must be at least 6 characters".into(),
            ));
        }
        if display_name.is_empty() {
            return Err(PosError::Validation("Display name is required".into()));
        }
        // Quick auth check before hashing outside the DB mutex.
        {
            let conn = self.lock();
            let _su = Self::require_super_admin(&conn, token)?;
            let exists: i64 = conn.query_row(
                "SELECT COUNT(*) FROM users WHERE username = ?1",
                params![username],
                |r| r.get(0),
            )?;
            if exists > 0 {
                return Err(PosError::Conflict("Username already exists".into()));
            }
        }
        let pw_hash = hash_password(&req.password);

        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM users WHERE username = ?1",
            params![username],
            |r| r.get(0),
        )?;
        if exists > 0 {
            return Err(PosError::Conflict("Username already exists".into()));
        }
        let font_size = normalize_font_size(req.font_size.as_deref().unwrap_or("normal"));
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO users (username, display_name, password_hash, role, active, font_size, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)",
            params![
                username,
                display_name,
                pw_hash,
                req.role.as_str(),
                font_size,
                now
            ],
        )?;
        let id = tx.last_insert_rowid();
        Self::log_activity(
            &tx,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "USER_CREATE",
            "user",
            &id.to_string(),
            &format!("Created user '{}' ({})", username, req.role.as_str()),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(User {
            id,
            username,
            display_name,
            role: req.role,
            active: true,
            font_size,
            created_at: now,
        })
    }

    pub fn update_user(&self, token: &str, req: UpdateUserRequest) -> PosResult<User> {
        let display_name = req.display_name.trim().to_string();
        if display_name.is_empty() {
            return Err(PosError::Validation("Display name is required".into()));
        }
        let validated_new_pw = if let Some(ref new_pw) = req.new_password {
            if !new_pw.is_empty() {
                if new_pw.trim().is_empty() || new_pw.len() < 6 {
                    return Err(PosError::Validation(
                        "New password must be at least 6 characters".into(),
                    ));
                }
                Some(new_pw.clone())
            } else {
                None
            }
        } else {
            None
        };
        let pw_changed = validated_new_pw.is_some();
        // Hash outside the DB mutex so PBKDF2 never blocks other requests.
        let new_pw_hash = validated_new_pw.as_deref().map(hash_password);

        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        if req.id == su.id && !req.active {
            return Err(PosError::Validation(
                "You cannot disable your own active Super Admin account".into(),
            ));
        }
        if req.id == su.id && req.role != UserRole::SuperAdmin {
            return Err(PosError::Validation(
                "You cannot remove Super Admin role from yourself".into(),
            ));
        }
        // Prevent losing the last active superadmin
        if !req.active || req.role != UserRole::SuperAdmin {
            let cur_role: Option<(String, i64)> = conn
                .query_row(
                    "SELECT role, active FROM users WHERE id = ?1",
                    params![req.id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((r, a)) = cur_role {
                if UserRole::from_db(&r).is_super_admin() && a != 0 {
                    let other_su: i64 = conn.query_row(
                        "SELECT COUNT(*) FROM users WHERE role = 'superadmin' AND active = 1 AND id != ?1",
                        params![req.id],
                        |r| r.get(0),
                    )?;
                    if other_su == 0 {
                        return Err(PosError::Validation(
                            "At least one active Super Admin account must remain".into(),
                        ));
                    }
                }
            }
        }
        let tx = conn.unchecked_transaction()?;
        let affected = tx.execute(
            "UPDATE users SET display_name = ?1, role = ?2, active = ?3 WHERE id = ?4",
            params![
                display_name,
                req.role.as_str(),
                if req.active { 1 } else { 0 },
                req.id
            ],
        )?;
        if affected == 0 {
            return Err(PosError::NotFound("User not found".into()));
        }
        if let Some(fs) = req.font_size {
            let normalized = normalize_font_size(&fs);
            tx.execute(
                "UPDATE users SET font_size = ?1 WHERE id = ?2",
                params![normalized, req.id],
            )?;
        }
        if let Some(hash) = new_pw_hash {
            tx.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                params![hash, req.id],
            )?;
        }
        if !req.active {
            tx.execute("DELETE FROM sessions WHERE user_id = ?1", params![req.id])?;
        } else if pw_changed {
            tx.execute(
                "DELETE FROM sessions WHERE user_id = ?1 AND token != ?2",
                params![req.id, token.trim()],
            )?;
        }
        let updated = tx.query_row(
            "SELECT id, username, display_name, role, active, COALESCE(font_size, 'normal'), created_at FROM users WHERE id = ?1",
            params![req.id],
            |r| {
                Ok(User {
                    id: r.get(0)?,
                    username: r.get(1)?,
                    display_name: r.get(2)?,
                    role: UserRole::from_db(&r.get::<_, String>(3)?),
                    active: r.get::<_, i64>(4)? != 0,
                    font_size: normalize_font_size(&r.get::<_, String>(5)?),
                    created_at: r.get(6)?,
                })
            },
        )?;
        Self::log_activity(
            &tx,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "USER_UPDATE",
            "user",
            &updated.id.to_string(),
            &format!(
                "Updated user '{}' (role={}, active={}, pw_reset={})",
                updated.username,
                updated.role.as_str(),
                updated.active,
                pw_changed
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(updated)
    }

    pub fn delete_user(&self, token: &str, user_id: i64) -> PosResult<()> {
        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        if user_id == su.id {
            return Err(PosError::Validation(
                "You cannot delete your own currently signed-in account".into(),
            ));
        }
        let target: Option<(String, String, i64)> = conn
            .query_row(
                "SELECT username, role, active FROM users WHERE id = ?1",
                params![user_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((uname, role_str, active)) = target else {
            return Err(PosError::NotFound("User not found".into()));
        };
        if UserRole::from_db(&role_str).is_super_admin() && active != 0 {
            let other_su: i64 = conn.query_row(
                "SELECT COUNT(*) FROM users WHERE role = 'superadmin' AND active = 1 AND id != ?1",
                params![user_id],
                |r| r.get(0),
            )?;
            if other_su == 0 {
                return Err(PosError::Validation(
                    "At least one active Super Admin account must remain".into(),
                ));
            }
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute("DELETE FROM sessions WHERE user_id = ?1", params![user_id])?;
        tx.execute("DELETE FROM users WHERE id = ?1", params![user_id])?;
        Self::log_activity(
            &tx,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "USER_DELETE",
            "user",
            &user_id.to_string(),
            &format!("Deleted user '{}' (role={})", uname, role_str),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Settings
    // -------------------------------------------------------------------------

    pub fn get_settings(&self, token: &str) -> PosResult<StoreSettings> {
        let conn = self.lock();
        let _user = Self::require_user(&conn, token)?;
        Self::load_settings(&conn)
    }

    pub fn update_settings(&self, token: &str, settings: StoreSettings) -> PosResult<StoreSettings> {
        self.update_settings_confirmed(token, settings, None)
    }

    pub fn update_settings_confirmed(
        &self,
        token: &str,
        mut settings: StoreSettings,
        confirm_password: Option<&str>,
    ) -> PosResult<StoreSettings> {
        if settings.store_name.trim().is_empty() {
            return Err(PosError::Validation("Store name is required".into()));
        }
        let (admin, current, pw_hash) = {
            let conn = self.lock();
            let admin = Self::require_admin(&conn, token)?;
            let current = Self::load_settings(&conn)?;
            let pw_hash = Self::password_hash_of(&conn, &admin)?;
            (admin, current, pw_hash)
        };
        settings.gstin = Self::validate_gstin(&settings.gstin, &current.gstin)?;
        if !(0.0..=100.0).contains(&settings.cashier_max_discount_percent) {
            return Err(PosError::Validation("Cashier discount limit must be between 0 and 100 percent".into()));
        }
        if !(0..=240).contains(&settings.auto_lock_minutes) {
            return Err(PosError::Validation("Auto-lock must be between 0 (off) and 240 minutes".into()));
        }
        settings.state_code = Self::validate_state_code(&settings.state_code)?;
        Self::validate_gstin_state_match(&settings.gstin, &settings.state_code)?;
        settings.store_name = settings.store_name.trim().to_string();
        settings.invoice_prefix = Self::validate_invoice_prefix(&settings.invoice_prefix)?;
        let paper = settings.default_paper_size.trim().to_ascii_lowercase();
        if !matches!(paper.as_str(), "58mm" | "80mm" | "a4") {
            return Err(PosError::Validation(
                "Invalid default paper size (use 58mm, 80mm, or a4)".into(),
            ));
        }
        settings.default_paper_size = paper;

        if current.require_refund_password && !settings.require_refund_password {
            let pw = confirm_password.unwrap_or("");
            if pw.is_empty() {
                return Err(PosError::Validation(
                    "Enter your password to disable refund password protection".into(),
                ));
            }
            self.confirm_password(&admin, &pw_hash, pw, "Incorrect password")?;
        }

        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")?;
            for (k, v) in settings.to_map() {
                stmt.execute(params![k, v])?;
            }
        }
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "SETTINGS_UPDATE",
            "settings",
            "store",
            &format!(
                "Updated store settings (refund_pw={}, neg_stock={}, preview={}, cashier_max_discount={}%, cashier_gst_change={}, auto_lock={}min)",
                settings.require_refund_password,
                settings.allow_negative_stock,
                settings.show_bill_preview,
                settings.cashier_max_discount_percent,
                settings.cashier_can_change_gst,
                settings.auto_lock_minutes
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::load_settings(&conn)
    }

    // -------------------------------------------------------------------------
    // Software Update Settings (persisted in encrypted settings table)
    // -------------------------------------------------------------------------

    fn read_update_config(conn: &Connection) -> (UpdateConfig, String) {
        let get_key = |k: &str| -> String {
            conn.query_row("SELECT value FROM settings WHERE key = ?", [k], |r| r.get(0))
                .unwrap_or_default()
        };
        let repo_raw = get_key("update_repo");
        let repo = if repo_raw.trim().is_empty() {
            "hariprasath-jd/tilvo-smart-bills".to_string()
        } else {
            repo_raw.trim().to_string()
        };
        let auto_raw = get_key("update_auto_check");
        let auto_check = !matches!(auto_raw.trim(), "false" | "0");
        let token = get_key("update_github_token").trim().to_string();
        let skipped_version = get_key("update_skipped_version").trim().to_string();
        let last_checked = get_key("update_last_checked").trim().to_string();
        let cfg = UpdateConfig {
            repo,
            auto_check,
            has_token: !token.is_empty(),
            skipped_version,
            last_checked,
        };
        (cfg, token)
    }

    fn validate_update_repo(raw: &str) -> PosResult<String> {
        let s = raw.trim().trim_matches('/');
        if s.is_empty() {
            return Ok("hariprasath-jd/tilvo-smart-bills".to_string());
        }
        let parts: Vec<&str> = s.split('/').collect();
        if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
            return Err(PosError::Validation(
                "GitHub repository must be in owner/repo format".into(),
            ));
        }
        for p in parts {
            if !p
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
            {
                return Err(PosError::Validation(
                    "GitHub repository contains invalid characters".into(),
                ));
            }
        }
        Ok(s.to_string())
    }

    pub fn load_update_config_internal(&self) -> (UpdateConfig, String) {
        let conn = self.lock();
        Self::read_update_config(&conn)
    }

    pub fn get_update_config(&self, token: &str) -> PosResult<UpdateConfig> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        Ok(Self::read_update_config(&conn).0)
    }

    pub fn save_update_config(
        &self,
        token: &str,
        req: SaveUpdateConfigRequest,
    ) -> PosResult<UpdateConfig> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let repo = Self::validate_update_repo(&req.repo)?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_repo', ?)",
            [&repo],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_auto_check', ?)",
            [if req.auto_check { "true" } else { "false" }],
        )?;
        if req.clear_token {
            tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_github_token', '')",
                [],
            )?;
        } else if let Some(new_tok) = req.github_token {
            let trimmed = new_tok.trim();
            if !trimmed.is_empty() {
                tx.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_github_token', ?)",
                    [trimmed],
                )?;
            }
        }
        if let Some(skip) = req.skipped_version {
            tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_skipped_version', ?)",
                [skip.trim()],
            )?;
        }
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "UPDATE_CONFIG",
            "settings",
            "updates",
            &format!("Updated update config (auto_check={})", req.auto_check),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(Self::read_update_config(&conn).0)
    }

    pub fn set_update_skipped_version(&self, token: &str, version: &str) -> PosResult<UpdateConfig> {
        let mut conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_skipped_version', ?)",
            [version.trim()],
        )?;
        self.persist_or_reload(&mut conn)?;
        Ok(Self::read_update_config(&conn).0)
    }

    pub fn record_update_checked(&self, iso_ts: &str) {
        let mut conn = self.lock();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_last_checked', ?)",
            [iso_ts],
        );
        let _ = self.persist_or_reload(&mut conn);
    }

    // -------------------------------------------------------------------------
    // Products & Inventory
    // -------------------------------------------------------------------------

    fn row_to_product(r: &rusqlite::Row<'_>) -> rusqlite::Result<Product> {
        Ok(Product {
            id: r.get(0)?,
            sku: r.get(1)?,
            barcode: r.get(2)?,
            name: r.get(3)?,
            category: r.get(4)?,
            hsn_code: r.get(5)?,
            unit: r.get(6)?,
            price_paise: r.get(7)?,
            cost_paise: r.get(8)?,
            gst_rate_bps: r.get(9)?,
            stock_qty: r.get(10)?,
            low_stock_threshold: r.get(11)?,
            active: r.get::<_, i64>(12)? != 0,
            updated_at: r.get(13)?,
            suppliers: Vec::new(),
        })
    }

    pub fn list_products(
        &self,
        token: &str,
        search: Option<&str>,
        category: Option<&str>,
        low_stock_only: bool,
        include_inactive: bool,
    ) -> PosResult<Vec<Product>> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let is_admin = user.role.is_admin_or_above();

        let mut sql = String::from(
            "SELECT id, sku, barcode, name, category, hsn_code, unit, price_paise, cost_paise,
                    gst_rate_bps, stock_qty, low_stock_threshold, active, updated_at
             FROM products WHERE 1=1",
        );
        let mut args: Vec<String> = Vec::new();
        if !include_inactive || !is_admin {
            sql.push_str(" AND active = 1");
        }
        if low_stock_only {
            sql.push_str(" AND stock_qty <= low_stock_threshold");
        }
        if let Some(cat) = category {
            let c = cat.trim();
            if !c.is_empty() && !c.eq_ignore_ascii_case("all") {
                sql.push_str(" AND category = ? COLLATE NOCASE");
                args.push(c.to_string());
            }
        }
        if let Some(q) = search {
            let qt = q.trim();
            if !qt.is_empty() {
                sql.push_str(
                    " AND (name LIKE ? ESCAPE '\\' OR sku LIKE ? ESCAPE '\\' OR barcode LIKE ? ESCAPE '\\' OR hsn_code LIKE ? ESCAPE '\\' OR category LIKE ? ESCAPE '\\'",
                );
                if is_admin {
                    sql.push_str(
                        " OR id IN (SELECT sp.product_id FROM supplier_products sp JOIN suppliers s ON s.id = sp.supplier_id
                                    WHERE s.name LIKE ? ESCAPE '\\')",
                    );
                }
                sql.push(')');
                let pat = format!("%{}%", Self::escape_like(qt));
                for _ in 0..(if is_admin { 6 } else { 5 }) {
                    args.push(pat.clone());
                }
            }
        }
        sql.push_str(" ORDER BY name ASC");

        let mut stmt = conn.prepare(&sql)?;
        let mut products = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), Self::row_to_product)?
            .collect::<Result<Vec<_>, _>>()?;
        if is_admin {
            let mut stmt = conn.prepare(
                "SELECT sp.product_id, s.name FROM supplier_products sp JOIN suppliers s ON s.id = sp.supplier_id
                 ORDER BY sp.updated_at DESC, s.name",
            )?;
            let mut names: std::collections::HashMap<i64, Vec<String>> = std::collections::HashMap::new();
            let links = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            for link in links {
                let (product_id, name) = link?;
                names.entry(product_id).or_default().push(name);
            }
            for p in &mut products {
                p.suppliers = names.remove(&p.id).unwrap_or_default();
            }
        } else {
            for p in &mut products {
                p.cost_paise = 0;
            }
        }
        Ok(products)
    }

    pub fn list_categories(&self, token: &str) -> PosResult<Vec<String>> {
        let conn = self.lock();
        let _user = Self::require_user(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT name FROM categories
             UNION
             SELECT DISTINCT TRIM(category) FROM products WHERE active = 1 AND TRIM(category) != ''
             ORDER BY 1 COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn list_category_records(&self, token: &str) -> PosResult<Vec<CategoryRecord>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT c.id, c.name,
                    (SELECT COUNT(*) FROM products p WHERE p.category = c.name COLLATE NOCASE) AS product_count,
                    c.created_at
             FROM categories c
             ORDER BY c.name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(CategoryRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                product_count: r.get(2)?,
                created_at: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn upsert_category(
        &self,
        token: &str,
        req: UpsertCategoryRequest,
    ) -> PosResult<CategoryRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(PosError::Validation("Category name is required".into()));
        }
        let now = Self::now_str();
        let is_edit = req.id.is_some();
        let tx = conn.unchecked_transaction()?;
        let id = if let Some(cid) = req.id {
            let old_name: String = tx
                .query_row(
                    "SELECT name FROM categories WHERE id = ?1",
                    params![cid],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| PosError::NotFound("Category not found".into()))?;
            let dup: i64 = tx.query_row(
                "SELECT COUNT(*) FROM categories WHERE name = ?1 COLLATE NOCASE AND id != ?2",
                params![name, cid],
                |r| r.get(0),
            )?;
            if dup > 0 {
                return Err(PosError::Conflict(format!(
                    "Category '{}' already exists",
                    name
                )));
            }
            tx.execute(
                "UPDATE categories SET name = ?1 WHERE id = ?2",
                params![name, cid],
            )?;
            tx.execute(
                "UPDATE products SET category = ?1, updated_at = ?2 WHERE category = ?3 COLLATE NOCASE",
                params![name, now, old_name],
            )?;
            cid
        } else {
            let dup: i64 = tx.query_row(
                "SELECT COUNT(*) FROM categories WHERE name = ?1 COLLATE NOCASE",
                params![name],
                |r| r.get(0),
            )?;
            if dup > 0 {
                return Err(PosError::Conflict(format!(
                    "Category '{}' already exists",
                    name
                )));
            }
            tx.execute(
                "INSERT INTO categories (name, created_at) VALUES (?1, ?2)",
                params![name, now],
            )?;
            tx.last_insert_rowid()
        };
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            if is_edit { "CATEGORY_UPDATE" } else { "CATEGORY_CREATE" },
            "category",
            &id.to_string(),
            &format!("{} category '{}'", if is_edit { "Updated" } else { "Created" }, name),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT c.id, c.name,
                    (SELECT COUNT(*) FROM products p WHERE p.category = c.name COLLATE NOCASE) AS product_count,
                    c.created_at
             FROM categories c WHERE c.id = ?1",
            params![id],
            |r| {
                Ok(CategoryRecord {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    product_count: r.get(2)?,
                    created_at: r.get(3)?,
                })
            },
        )
        .map_err(Into::into)
    }

    pub fn delete_category(&self, token: &str, category_id: i64) -> PosResult<()> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let (name, count): (String, i64) = conn
            .query_row(
                "SELECT c.name,
                        (SELECT COUNT(*) FROM products p WHERE p.category = c.name COLLATE NOCASE)
                 FROM categories c WHERE c.id = ?1",
                params![category_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Category not found".into()))?;
        if count > 0 {
            return Err(PosError::Conflict(format!(
                "Cannot delete '{}' because {} product(s) use it. Rename or reassign them first.",
                name, count
            )));
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute("DELETE FROM categories WHERE id = ?1", params![category_id])?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "CATEGORY_DELETE",
            "category",
            &category_id.to_string(),
            &format!("Deleted category '{}'", name),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    /// "Egg", "egg" and " EGG " are one product name.
    fn product_name_key(name: &str) -> String {
        name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
    }

    /// Products on sale, by name key. Archived products do not hold on to their name.
    fn active_product_names(conn: &Connection) -> PosResult<HashMap<String, (i64, String)>> {
        let mut stmt = conn.prepare("SELECT id, sku, name FROM products WHERE active = 1 ORDER BY id DESC")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))?;
        rows.map(|row| row.map(|(id, sku, name)| (Self::product_name_key(&name), (id, sku))).map_err(Into::into))
            .collect()
    }

    pub fn upsert_product(&self, token: &str, req: UpsertProductRequest) -> PosResult<Product> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let settings = Self::load_settings(&conn)?;

        let sku = req.sku.trim().to_string();
        let name = req.name.trim().to_string();
        if sku.is_empty() || name.is_empty() {
            return Err(PosError::Validation("SKU and product name are required".into()));
        }
        if req.price_paise < 0 {
            return Err(PosError::Validation("Price cannot be negative".into()));
        }
        if req.price_paise > 1_000_000_000_000 {
            return Err(PosError::Validation("Price exceeds maximum supported amount".into()));
        }
        if req.cost_paise < 0 || req.cost_paise > 1_000_000_000_000 {
            return Err(PosError::Validation("Cost price must be between 0 and max supported amount".into()));
        }
        if !(0..=crate::gst::MAX_GST_RATE_BPS).contains(&req.gst_rate_bps) {
            return Err(PosError::Validation(
                "GST rate must be between 0% and 40%".into(),
            ));
        }
        if !req.stock_qty.is_finite() || !req.low_stock_threshold.is_finite() {
            return Err(PosError::Validation(
                "Stock quantity and threshold must be valid numbers".into(),
            ));
        }
        if req.stock_qty.abs() > MAX_STOCK_QTY || req.low_stock_threshold > MAX_STOCK_QTY {
            return Err(PosError::Validation("Stock quantity is too large".into()));
        }
        if req.low_stock_threshold < 0.0 {
            return Err(PosError::Validation(
                "Low stock threshold cannot be negative".into(),
            ));
        }
        let stock_qty = (req.stock_qty * 1000.0).round() / 1000.0;
        if !settings.allow_negative_stock && stock_qty < -1e-6 {
            return Err(PosError::Validation(
                "Stock quantity cannot be negative (enable negative stock in Settings to override)".into(),
            ));
        }
        let category = if req.category.trim().is_empty() {
            "General".to_string()
        } else {
            req.category.trim().to_string()
        };
        let unit = if req.unit.trim().is_empty() {
            "pcs".to_string()
        } else {
            req.unit.trim().to_string()
        };
        let now = Self::now_str();
        let is_edit = req.id.is_some();
        let before: Option<(i64, i64, i64, bool)> = match req.id {
            Some(pid) => conn
                .query_row(
                    "SELECT price_paise, cost_paise, gst_rate_bps, active FROM products WHERE id = ?1",
                    params![pid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?,
            None => None,
        };

        let tx = conn.unchecked_transaction()?;
        // Older data may already hold two products with one name: those stay editable
        // as long as the edit does not touch the name.
        let name_key = Self::product_name_key(&name);
        let keeps_name = match req.id {
            Some(id) => tx
                .query_row("SELECT name, active FROM products WHERE id = ?1", params![id], |r| {
                    Ok(Self::product_name_key(&r.get::<_, String>(0)?) == name_key && r.get::<_, i64>(1)? == 1)
                })
                .optional()?
                .unwrap_or(false),
            None => false,
        };
        if req.active && !keeps_name {
            if let Some((other, other_sku)) = Self::active_product_names(&tx)?.get(&name_key) {
                if Some(*other) != req.id {
                    return Err(PosError::Conflict(format!(
                        "A product named '{}' already exists (SKU {})",
                        name, other_sku
                    )));
                }
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO categories (name, created_at) VALUES (?1, ?2)",
            params![category, now],
        )?;
        let category_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM categories WHERE LOWER(TRIM(name)) = LOWER(TRIM(?1)) LIMIT 1",
                params![category],
                |r| r.get(0),
            )
            .optional()?;

        let id = if let Some(existing_id) = req.id {
            let prev_stock: f64 = tx
                .query_row(
                    "SELECT stock_qty FROM products WHERE id = ?1",
                    params![existing_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| PosError::NotFound("Product not found".into()))?;
            let dup: i64 = tx.query_row(
                "SELECT COUNT(*) FROM products WHERE sku = ?1 AND id != ?2",
                params![sku, existing_id],
                |r| r.get(0),
            )?;
            if dup > 0 {
                return Err(PosError::Conflict(format!("SKU '{}' already exists", sku)));
            }

            Self::note_price_change(&tx, existing_id, Some(req.price_paise), req.cost_paise, "Product Edit", "", &admin.display_name, &now)?;
            // Always preserve server-side stock_qty on product metadata edits so stock updates
            // only flow through Stock-In bills / explicit movements and never get clobbered by stale snapshots.
            tx.execute(
                "UPDATE products
                 SET sku = ?1, barcode = ?2, name = ?3, category = ?4, category_id = ?5, hsn_code = ?6,
                     unit = ?7, price_paise = ?8, cost_paise = ?9, gst_rate_bps = ?10,
                     stock_qty = ?11, low_stock_threshold = ?12, active = ?13, updated_at = ?14
                 WHERE id = ?15",
                params![
                    sku,
                    req.barcode.trim(),
                    name,
                    category,
                    category_id,
                    req.hsn_code.trim(),
                    unit,
                    req.price_paise,
                    req.cost_paise,
                    req.gst_rate_bps,
                    prev_stock,
                    req.low_stock_threshold,
                    if req.active { 1 } else { 0 },
                    now,
                    existing_id
                ],
            )?;
            existing_id
        } else {
            let dup: i64 = tx.query_row(
                "SELECT COUNT(*) FROM products WHERE sku = ?1",
                params![sku],
                |r| r.get(0),
            )?;
            if dup > 0 {
                return Err(PosError::Conflict(format!("SKU '{}' already exists", sku)));
            }
            tx.execute(
                "INSERT INTO products (sku, barcode, name, category, category_id, hsn_code, unit, price_paise, cost_paise,
                                       gst_rate_bps, stock_qty, low_stock_threshold, active, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                params![
                    sku,
                    req.barcode.trim(),
                    name,
                    category,
                    category_id,
                    req.hsn_code.trim(),
                    unit,
                    req.price_paise,
                    req.cost_paise,
                    req.gst_rate_bps,
                    stock_qty,
                    req.low_stock_threshold,
                    if req.active { 1 } else { 0 },
                    now
                ],
            )?;
            let new_id = tx.last_insert_rowid();
            Self::note_first_price(&tx, new_id, "Product Added", &admin.display_name, &now)?;
            if stock_qty.abs() > 1e-6 {
                tx.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Opening Stock', '', ?3, ?4)",
                    params![new_id, stock_qty, admin.display_name, now],
                )?;
            }
            new_id
        };

        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            if is_edit { "PRODUCT_UPDATE" } else { "PRODUCT_CREATE" },
            "product",
            &id.to_string(),
            &match before {
                Some((price, cost, gst, was_active)) => format!(
                    "Updated product '{}' ({}) price=Rs.{} -> Rs.{} cost=Rs.{} -> Rs.{} gst={}% -> {}%{}",
                    name,
                    sku,
                    rs(price),
                    rs(req.price_paise),
                    rs(cost),
                    rs(req.cost_paise),
                    gst as f64 / 100.0,
                    req.gst_rate_bps as f64 / 100.0,
                    match (was_active, req.active) {
                        (true, false) => " switched off",
                        (false, true) => " switched on",
                        _ => "",
                    }
                ),
                None => format!(
                    "Added product '{}' ({}) price=Rs.{} cost=Rs.{} stock={}",
                    name,
                    sku,
                    rs(req.price_paise),
                    rs(req.cost_paise),
                    stock_qty
                ),
            },
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT id, sku, barcode, name, category, hsn_code, unit, price_paise, cost_paise,
                    gst_rate_bps, stock_qty, low_stock_threshold, active, updated_at
             FROM products WHERE id = ?1",
            params![id],
            Self::row_to_product,
        )
        .map_err(Into::into)
    }

    pub fn delete_product(&self, token: &str, product_id: i64) -> PosResult<()> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        let pname: String = tx
            .query_row("SELECT name FROM products WHERE id = ?1", params![product_id], |r| r.get(0))
            .unwrap_or_default();
        let affected = tx.execute(
            "UPDATE products SET active = 0, updated_at = ?1 WHERE id = ?2",
            params![Self::now_str(), product_id],
        )?;
        if affected == 0 {
            return Err(PosError::NotFound("Product not found".into()));
        }
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "PRODUCT_DELETE",
            "product",
            &product_id.to_string(),
            &format!("Deactivated product '{}'", pname),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    pub fn adjust_stock(&self, token: &str, req: StockAdjustmentRequest) -> PosResult<Product> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        let delta_rounded = (req.delta_qty * 1000.0).round() / 1000.0;
        if !req.delta_qty.is_finite() || delta_rounded.abs() < 1e-6 {
            return Err(PosError::Validation("Quantity adjustment cannot be zero".into()));
        }
        let tx = conn.unchecked_transaction()?;
        let (pname, cur_stock): (String, f64) = tx
            .query_row(
                "SELECT name, stock_qty FROM products WHERE id = ?1",
                params![req.product_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Product not found".into()))?;
        let new_stock = ((cur_stock + delta_rounded) * 1000.0).round() / 1000.0;
        if new_stock.abs() > MAX_STOCK_QTY {
            return Err(PosError::Validation("Stock quantity is too large".into()));
        }
        if !settings.allow_negative_stock && new_stock < -1e-6 {
            return Err(PosError::Validation(format!(
                "Stock for '{}' cannot go below zero (current: {}, change: {})",
                pname, cur_stock, delta_rounded
            )));
        }
        let reason = if req.reason.trim().is_empty() {
            "Manual Adjustment"
        } else {
            req.reason.trim()
        };
        let now = Self::now_str();
        tx.execute(
            "UPDATE products SET stock_qty = ROUND(stock_qty + ?1, 3), updated_at = ?2 WHERE id = ?3",
            params![delta_rounded, now, req.product_id],
        )?;
        tx.execute(
            "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                req.product_id,
                delta_rounded,
                reason,
                req.ref_no.trim(),
                admin.display_name,
                now
            ],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "STOCK_ADJUST",
            "product",
            &req.product_id.to_string(),
            &format!("Adjusted stock for '{}' by {} ({})", pname, delta_rounded, reason),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT id, sku, barcode, name, category, hsn_code, unit, price_paise, cost_paise,
                    gst_rate_bps, stock_qty, low_stock_threshold, active, updated_at
             FROM products WHERE id = ?1",
            params![req.product_id],
            Self::row_to_product,
        )
        .map_err(Into::into)
    }

    fn csv_safe(s: String) -> String {
        if let Some(first) = s.chars().next() {
            if matches!(first, '=' | '+' | '-' | '@' | '\t' | '\r') {
                return format!("'{}", s);
            }
        }
        s
    }

    /// Call before the product is updated. Writes nothing when both prices stay the same.
    #[allow(clippy::too_many_arguments)]
    fn note_price_change(
        tx: &Connection,
        product_id: i64,
        new_price: Option<i64>,
        new_cost: i64,
        source: &str,
        ref_no: &str,
        user: &str,
        now: &str,
    ) -> PosResult<()> {
        tx.execute(
            "INSERT INTO product_price_changes (product_id, old_price_paise, new_price_paise, old_cost_paise,
                                                new_cost_paise, source, ref_no, user_name, created_at)
             SELECT id, price_paise, COALESCE(?2, price_paise), cost_paise, ?3, ?4, ?5, ?6, ?7
             FROM products WHERE id = ?1 AND (price_paise != COALESCE(?2, price_paise) OR cost_paise != ?3)",
            params![product_id, new_price, new_cost, source, ref_no, user, now],
        )?;
        Ok(())
    }

    fn note_first_price(tx: &Connection, product_id: i64, source: &str, user: &str, now: &str) -> PosResult<()> {
        tx.execute(
            "INSERT INTO product_price_changes (product_id, new_price_paise, new_cost_paise, source, user_name, created_at)
             SELECT id, price_paise, cost_paise, ?2, ?3, ?4 FROM products WHERE id = ?1",
            params![product_id, source, user, now],
        )?;
        Ok(())
    }

    /// Selling and cost price changes, newest first.
    pub fn list_price_changes(&self, token: &str, f: PriceChangeFilter) -> PosResult<Vec<PriceChange>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let (from, to) = Self::validate_date_range(Some(&f.from), Some(&f.to))?;
        let only = match f.kind.as_str() {
            "price" => "c.old_price_paise IS NOT c.new_price_paise",
            "cost" => "c.old_cost_paise IS NOT c.new_cost_paise",
            _ => "1",
        };
        // '%' and '_' typed in the search stand for themselves.
        let like = f.search.trim().to_lowercase().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        let mut stmt = conn.prepare(&format!(
            "SELECT c.id, c.product_id, p.name, p.sku, c.old_price_paise, c.new_price_paise, c.old_cost_paise,
                    c.new_cost_paise, c.source, c.ref_no, c.user_name, c.created_at
             FROM product_price_changes c JOIN products p ON p.id = c.product_id
             WHERE (?1 IS NULL OR c.product_id = ?1) AND {only}
               AND (?2 = '%%' OR LOWER(p.name) LIKE ?2 ESCAPE '\\' OR LOWER(p.sku) LIKE ?2 ESCAPE '\\' OR LOWER(p.barcode) LIKE ?2 ESCAPE '\\')
               AND (?3 IS NULL OR substr(c.created_at, 1, 10) >= ?3)
               AND (?4 IS NULL OR substr(c.created_at, 1, 10) <= ?4)
             ORDER BY c.id DESC LIMIT ?5"
        ))?;
        let rows = stmt.query_map(params![f.product_id, format!("%{}%", like), from, to, f.limit.clamp(1, 50_000)], |r| {
            Ok(PriceChange {
                id: r.get(0)?,
                product_id: r.get(1)?,
                product_name: r.get(2)?,
                sku: r.get(3)?,
                old_price_paise: r.get(4)?,
                new_price_paise: r.get(5)?,
                old_cost_paise: r.get(6)?,
                new_cost_paise: r.get(7)?,
                source: r.get(8)?,
                ref_no: r.get(9)?,
                user_name: r.get(10)?,
                created_at: r.get(11)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn list_stock_movements(&self, token: &str, limit: i64) -> PosResult<Vec<StockMovement>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT m.id, m.product_id, p.name, p.sku, m.delta_qty, m.reason, m.ref_no, m.user_name, m.created_at
             FROM stock_movements m
             JOIN products p ON p.id = m.product_id
             ORDER BY m.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 50_000)], |r| {
            Ok(StockMovement {
                id: r.get(0)?,
                product_id: r.get(1)?,
                product_name: r.get(2)?,
                sku: r.get(3)?,
                delta_qty: r.get(4)?,
                reason: r.get(5)?,
                ref_no: r.get(6)?,
                user_name: r.get(7)?,
                created_at: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn export_products_csv(&self, token: &str) -> PosResult<String> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT sku, barcode, name, category, hsn_code, unit, price_paise, cost_paise,
                    gst_rate_bps, stock_qty, low_stock_threshold, active
             FROM products ORDER BY sku ASC",
        )?;
        let mut wtr = csv::Writer::from_writer(Vec::new());
        wtr.write_record([
            "sku",
            "barcode",
            "name",
            "category",
            "hsn_code",
            "unit",
            "price_inr",
            "cost_inr",
            "gst_percent",
            "stock_qty",
            "low_stock_threshold",
            "active",
        ])?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i32>(8)?,
                r.get::<_, f64>(9)?,
                r.get::<_, f64>(10)?,
                r.get::<_, i64>(11)?,
            ))
        })?;
        for row in rows {
            let (sku, bc, name, cat, hsn, unit, price, cost, gst, stock, thresh, active) = row?;
            wtr.write_record([
                Self::csv_safe(sku),
                Self::csv_safe(bc),
                Self::csv_safe(name),
                Self::csv_safe(cat),
                Self::csv_safe(hsn),
                Self::csv_safe(unit),
                format!("{:.2}", price as f64 / 100.0),
                format!("{:.2}", cost as f64 / 100.0),
                format!("{:.2}", gst as f64 / 100.0),
                format!("{}", stock),
                format!("{}", thresh),
                if active != 0 { "1" } else { "0" }.to_string(),
            ])?;
        }
        let bytes = wtr.into_inner().map_err(|e| PosError::Validation(e.to_string()))?;
        String::from_utf8(bytes).map_err(|e| PosError::Validation(e.to_string()))
    }

    pub fn import_products_csv(&self, token: &str, csv_text: &str) -> PosResult<CsvImportResult> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        let mut rdr = csv::ReaderBuilder::new()
            .trim(csv::Trim::All)
            .flexible(true)
            .from_reader(csv_text.as_bytes());
        let headers = rdr
            .headers()?
            .iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .collect::<Vec<_>>();
        let idx = |name: &str| headers.iter().position(|h| h == name);

        let Some(sku_i) = idx("sku") else {
            return Err(PosError::Validation("CSV must contain a 'sku' column".into()));
        };
        let Some(name_i) = idx("name") else {
            return Err(PosError::Validation("CSV must contain a 'name' column".into()));
        };
        let Some(price_i) = idx("price_inr").or_else(|| idx("price")) else {
            return Err(PosError::Validation(
                "CSV must contain a 'price_inr' or 'price' column".into(),
            ));
        };

        let bc_i = idx("barcode");
        let cat_i = idx("category");
        let hsn_i = idx("hsn_code").or_else(|| idx("hsn"));
        let unit_i = idx("unit");
        let cost_i = idx("cost_inr").or_else(|| idx("cost"));
        let gst_i = idx("gst_percent").or_else(|| idx("gst"));
        let stock_i = idx("stock_qty").or_else(|| idx("stock"));
        let thresh_i = idx("low_stock_threshold");
        let active_i = idx("active");

        let now = Self::now_str();
        let mut result = CsvImportResult {
            inserted: 0,
            updated: 0,
            skipped: 0,
            errors: Vec::new(),
        };

        let tx = conn.unchecked_transaction()?;
        let mut names = Self::active_product_names(&tx)?;
        for (row_num, rec_res) in rdr.records().enumerate() {
            let line = row_num + 2;
            let rec = match rec_res {
                Ok(r) => r,
                Err(e) => {
                    result.skipped += 1;
                    result.errors.push(format!("Row {}: {}", line, e));
                    continue;
                }
            };
            let field = |opt: Option<usize>| opt.and_then(|i| rec.get(i)).unwrap_or("").trim();
            let has_val = |opt: Option<usize>| opt.is_some() && !field(opt).is_empty();
            let sku = field(Some(sku_i));
            let name = field(Some(name_i));
            if sku.is_empty() || name.is_empty() {
                result.skipped += 1;
                result.errors.push(format!("Row {}: SKU or name is empty", line));
                continue;
            }
            let price_inr: f64 = match field(Some(price_i)).parse::<f64>() {
                Ok(v) if v.is_finite() && (0.0..=10_000_000_000.0).contains(&v) => v,
                _ => {
                    result.skipped += 1;
                    result.errors.push(format!("Row {}: invalid price", line));
                    continue;
                }
            };
            let price_paise = (price_inr * 100.0).round() as i64;

            let parsed_cost: Option<i64> = if has_val(cost_i) {
                match field(cost_i).parse::<f64>() {
                    Ok(v) if v.is_finite() && (0.0..=10_000_000_000.0).contains(&v) => {
                        Some((v * 100.0).round() as i64)
                    }
                    _ => {
                        result.skipped += 1;
                        result.errors.push(format!("Row {}: invalid cost price", line));
                        continue;
                    }
                }
            } else {
                None
            };

            let parsed_gst: Option<i32> = if has_val(gst_i) {
                match field(gst_i).parse::<f64>() {
                    Ok(v) if v.is_finite() && (0.0..=40.0).contains(&v) => {
                        Some((v * 100.0).round() as i32)
                    }
                    _ => {
                        result.skipped += 1;
                        result.errors.push(format!(
                            "Row {}: invalid GST percent '{}' (use number 0-40)",
                            line,
                            field(gst_i)
                        ));
                        continue;
                    }
                }
            } else {
                None
            };

            let parsed_stock: Option<f64> = if has_val(stock_i) {
                match field(stock_i).parse::<f64>() {
                    Ok(v) if v.is_finite() && v.abs() <= 1_000_000_000.0 => {
                        let rounded = (v * 1000.0).round() / 1000.0;
                        if !settings.allow_negative_stock && rounded < -1e-6 {
                            result.skipped += 1;
                            result.errors.push(format!("Row {}: negative stock is disabled", line));
                            continue;
                        }
                        Some(rounded)
                    }
                    _ => {
                        result.skipped += 1;
                        result.errors.push(format!("Row {}: invalid stock quantity", line));
                        continue;
                    }
                }
            } else {
                None
            };

            let parsed_thresh: Option<f64> = if has_val(thresh_i) {
                match field(thresh_i).parse::<f64>() {
                    Ok(v) if (0.0..=MAX_STOCK_QTY).contains(&v) => Some(v),
                    _ => {
                        result.skipped += 1;
                        result.errors.push(format!("Row {}: invalid low_stock_threshold", line));
                        continue;
                    }
                }
            } else {
                None
            };

            let parsed_active: Option<i64> = if has_val(active_i) {
                match field(active_i) {
                    "0" | "false" | "FALSE" | "no" => Some(0),
                    "1" | "true" | "TRUE" | "yes" => Some(1),
                    _ => {
                        result.skipped += 1;
                        result.errors.push(format!("Row {}: invalid active flag", line));
                        continue;
                    }
                }
            } else {
                None
            };

            let existing_row: Option<ExistingCsvProductRow> = tx
                .query_row(
                    "SELECT id, barcode, category, hsn_code, unit, cost_paise, gst_rate_bps,
                            stock_qty, low_stock_threshold, active
                     FROM products WHERE sku = ?1",
                    params![sku],
                    |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get(2)?,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                            r.get(6)?,
                            r.get(7)?,
                            r.get(8)?,
                            r.get(9)?,
                        ))
                    },
                )
                .optional()?;

            // Same rule as the product form: a new or changed name must be free.
            let old_name: Option<String> = tx
                .query_row("SELECT name FROM products WHERE sku = ?1", params![sku], |r| r.get(0))
                .optional()?;
            let pid = existing_row.as_ref().map(|row| row.0);
            let was_active = existing_row.as_ref().is_some_and(|row| row.9 == 1);
            let is_active = parsed_active.unwrap_or(if existing_row.is_some() && !was_active { 0 } else { 1 }) == 1;
            let name_key = Self::product_name_key(name);
            let old_key = old_name.map(|n| Self::product_name_key(&n));
            let keeps_name = was_active && old_key.as_deref() == Some(name_key.as_str());
            if is_active && !keeps_name {
                if let Some((other, other_sku)) = names.get(&name_key) {
                    if Some(*other) != pid {
                        result.skipped += 1;
                        result.errors.push(format!(
                            "Row {}: a product named '{}' already exists (SKU {})",
                            line, name, other_sku
                        ));
                        continue;
                    }
                }
            }
            if let Some(old) = old_key.filter(|_| !(is_active && keeps_name)) {
                if names.get(&old).map(|n| n.0) == pid {
                    names.remove(&old);
                }
            }

            if let Some((pid, ex_bc, ex_cat, ex_hsn, ex_unit, ex_cost, ex_gst, ex_stock, ex_thresh, ex_active)) = existing_row {
                let bc = if has_val(bc_i) { field(bc_i).to_string() } else { ex_bc };
                let category = if has_val(cat_i) { field(cat_i).to_string() } else { ex_cat };
                let hsn = if has_val(hsn_i) { field(hsn_i).to_string() } else { ex_hsn };
                let unit = if has_val(unit_i) { field(unit_i).to_string() } else { ex_unit };
                let cost_paise = parsed_cost.unwrap_or(ex_cost);
                let gst_bps = parsed_gst.unwrap_or(ex_gst);
                let stock_qty = parsed_stock.unwrap_or(ex_stock);
                let thresh = parsed_thresh.unwrap_or(ex_thresh);
                let active = parsed_active.unwrap_or(ex_active);

                tx.execute(
                    "INSERT OR IGNORE INTO categories (name, created_at) VALUES (?1, ?2)",
                    params![category, now],
                )?;
                Self::note_price_change(&tx, pid, Some(price_paise), cost_paise, "CSV Import", "", &admin.display_name, &now)?;
                tx.execute(
                    "UPDATE products SET barcode=?1, name=?2, category=?3, hsn_code=?4, unit=?5,
                                         price_paise=?6, cost_paise=?7, gst_rate_bps=?8, stock_qty=?9,
                                         low_stock_threshold=?10, active=?11, updated_at=?12
                     WHERE id=?13",
                    params![
                        bc,
                        name,
                        category,
                        hsn,
                        unit,
                        price_paise,
                        cost_paise,
                        gst_bps,
                        stock_qty,
                        thresh,
                        active,
                        now,
                        pid
                    ],
                )?;
                let delta = ((stock_qty - ex_stock) * 1000.0).round() / 1000.0;
                if delta.abs() > 1e-6 {
                    tx.execute(
                        "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                         VALUES (?1, ?2, 'CSV Import Update', '', ?3, ?4)",
                        params![pid, delta, admin.display_name, now],
                    )?;
                }
                if is_active && !keeps_name {
                    names.insert(name_key, (pid, sku.to_string()));
                }
                result.updated += 1;
            } else {
                let category = if has_val(cat_i) { field(cat_i) } else { "General" };
                let unit = if has_val(unit_i) { field(unit_i) } else { "pcs" };
                let cost_paise = parsed_cost.unwrap_or(0);
                let gst_bps = parsed_gst.unwrap_or(0);
                let stock_qty = parsed_stock.unwrap_or(0.0);
                let thresh = parsed_thresh.unwrap_or(5.0);
                let active = parsed_active.unwrap_or(1);

                tx.execute(
                    "INSERT OR IGNORE INTO categories (name, created_at) VALUES (?1, ?2)",
                    params![category, now],
                )?;
                tx.execute(
                    "INSERT INTO products (sku, barcode, name, category, hsn_code, unit, price_paise, cost_paise,
                                           gst_rate_bps, stock_qty, low_stock_threshold, active, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    params![
                        sku,
                        field(bc_i),
                        name,
                        category,
                        field(hsn_i),
                        unit,
                        price_paise,
                        cost_paise,
                        gst_bps,
                        stock_qty,
                        thresh,
                        active,
                        now
                    ],
                )?;
                let pid = tx.last_insert_rowid();
                Self::note_first_price(&tx, pid, "CSV Import", &admin.display_name, &now)?;
                if stock_qty.abs() > 1e-6 {
                    tx.execute(
                        "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                         VALUES (?1, ?2, 'CSV Import', '', ?3, ?4)",
                        params![pid, stock_qty, admin.display_name, now],
                    )?;
                }
                if is_active {
                    names.insert(name_key, (pid, sku.to_string()));
                }
                result.inserted += 1;
            }
        }
        crate::db::link_product_categories(&tx)?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "PRODUCT_CSV_IMPORT",
            "product",
            "csv",
            &format!(
                "CSV import: inserted={}, updated={}, skipped={}",
                result.inserted, result.updated, result.skipped
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(result)
    }

    // -------------------------------------------------------------------------
    // Customers
    // -------------------------------------------------------------------------

    fn row_to_customer(r: &rusqlite::Row<'_>) -> rusqlite::Result<Customer> {
        Ok(Customer {
            id: r.get(0)?,
            name: r.get(1)?,
            phone: r.get(2)?,
            email: r.get(3)?,
            gstin: r.get(4)?,
            state_code: r.get(5)?,
            address: r.get(6)?,
            loyalty_points: r.get(7)?,
            total_spent_paise: r.get(8)?,
            unpaid_balance_paise: r.get(9)?,
            unpaid_bill_count: r.get(10)?,
            created_at: r.get(11)?,
            opening_balance_paise: r.get(12)?,
            opening_balance_date: r.get(13)?,
            opening_due_paise: r.get(14)?,
        })
    }

    /// Read with `row_to_customer`.
    const CUSTOMER_SELECT: &'static str = "
        SELECT id, name, phone, email, gstin, state_code, address, 0, total_spent_paise,
               bill_due + opening_due, bill_count, created_at,
               opening_balance_paise, opening_balance_date, opening_due
        FROM (SELECT c.*,
                     COALESCE((SELECT SUM(s.balance_due_paise) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0), 0) AS bill_due,
                     (SELECT COUNT(*) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0) AS bill_count,
                     c.opening_balance_paise - COALESCE((SELECT SUM(cp.amount_paise) FROM customer_payments cp WHERE cp.customer_id = c.id AND cp.voided_at = ''), 0) AS opening_due
              FROM customers c) ";

    fn customer_by_id(conn: &Connection, id: i64) -> PosResult<Customer> {
        conn.query_row(&format!("{} WHERE id = ?1", Self::CUSTOMER_SELECT), params![id], Self::row_to_customer)
            .optional()?
            .ok_or_else(|| PosError::NotFound("Customer not found".into()))
    }

    pub fn list_customers(&self, token: &str, search: Option<&str>) -> PosResult<Vec<Customer>> {
        let conn = self.lock();
        let _user = Self::require_user(&conn, token)?;
        let (filter, args) = if let Some(q) = search.filter(|s| !s.trim().is_empty()) {
            let pat = format!("%{}%", Self::escape_like(q.trim()));
            (
                "WHERE name LIKE ?1 ESCAPE '\\' OR phone LIKE ?1 ESCAPE '\\' OR gstin LIKE ?1 ESCAPE '\\' OR email LIKE ?1 ESCAPE '\\'",
                vec![pat],
            )
        } else {
            ("", vec![])
        };
        let mut stmt = conn.prepare(&format!("{} {} ORDER BY name ASC", Self::CUSTOMER_SELECT, filter))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), Self::row_to_customer)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_customer_detail(&self, token: &str, customer_id: i64) -> PosResult<CustomerDetail> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let customer = Self::customer_by_id(&conn, customer_id)?;

        let is_admin = user.role.is_admin_or_above();
        let uid = user.id;
        let mut s_stmt = conn.prepare(
            "SELECT s.id, s.invoice_no, s.customer_name, s.cashier_name,
                    (SELECT COUNT(*) FROM sale_items si WHERE si.sale_id = s.id),
                    s.grand_total_paise, s.total_tax_paise, s.payment_method,
                    COALESCE(s.paid_amount_paise, s.grand_total_paise),
                    COALESCE(s.balance_due_paise, 0),
                    COALESCE(s.payment_status, 'paid'),
                    s.status, s.created_at, s.cashier_id,
                    (SELECT r.invoice_no FROM sales r WHERE r.repurchased_from_id = s.id LIMIT 1)
             FROM sales s
             WHERE s.customer_id = ?1
             ORDER BY s.created_at DESC, s.id DESC",
        )?;
        let sales = s_stmt
            .query_map(params![customer_id], |r| {
                let status: String = r.get(11)?;
                let created_at: String = r.get(12)?;
                let cashier_id: Option<i64> = r.get(13)?;
                let editable = status == "completed"
                    && (is_admin || (cashier_id == Some(uid) && Self::is_within_one_hour(&created_at)));
                Ok(SaleSummary {
                    id: r.get(0)?,
                    invoice_no: r.get(1)?,
                    customer_name: r.get(2)?,
                    cashier_name: r.get(3)?,
                    item_count: r.get(4)?,
                    grand_total_paise: r.get(5)?,
                    total_tax_paise: r.get(6)?,
                    payment_method: r.get(7)?,
                    paid_amount_paise: r.get(8)?,
                    balance_due_paise: r.get(9)?,
                    payment_status: r.get(10)?,
                    status,
                    created_at,
                    editable,
                    repurchased_invoice_no: r.get(14)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut p_stmt = conn.prepare(
            "SELECT sp.id, sp.sale_id, COALESCE(s.invoice_no, ''), sp.customer_id,
                    sp.amount_paise, sp.payment_method, COALESCE(sp.kind, 'payment'), sp.paid_at, sp.notes,
                    sp.created_by, sp.created_at,
                    COALESCE(sp.voided_at, ''), COALESCE(sp.void_reason, ''), COALESCE(sp.voided_by, '')
             FROM sale_payments sp
             LEFT JOIN sales s ON s.id = sp.sale_id
             WHERE sp.customer_id = ?1 OR s.customer_id = ?1
             ORDER BY sp.paid_at DESC, sp.id DESC",
        )?;
        let payments = p_stmt
            .query_map(params![customer_id], |r| {
                Ok(SalePayment {
                    id: r.get(0)?,
                    sale_id: r.get(1)?,
                    invoice_no: r.get(2)?,
                    customer_id: r.get(3)?,
                    amount_paise: r.get(4)?,
                    payment_method: r.get(5)?,
                    kind: r.get(6)?,
                    paid_at: r.get(7)?,
                    notes: r.get(8)?,
                    created_by: r.get(9)?,
                    created_at: r.get(10)?,
                    voided_at: r.get(11)?,
                    void_reason: r.get(12)?,
                    voided_by: r.get(13)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut op_stmt = conn.prepare(
            "SELECT id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at,
                    voided_at, void_reason, voided_by
             FROM customer_payments WHERE customer_id = ?1 ORDER BY paid_at DESC, id DESC",
        )?;
        let opening_payments = op_stmt
            .query_map(params![customer_id], Self::row_to_customer_payment)?
            .collect::<Result<Vec<_>, _>>()?;

        let mut total_bills: i64 = 0;
        let mut total_spent_paise: i64 = 0;
        let mut total_paid_paise: i64 = customer.opening_balance_paise - customer.opening_due_paise;
        let mut total_due_paise: i64 = customer.opening_due_paise;
        let mut unpaid_bill_count: i64 = 0;
        for s in &sales {
            if s.status == "completed" {
                total_bills += 1;
                total_spent_paise += s.grand_total_paise;
                total_paid_paise += s.paid_amount_paise;
                if s.balance_due_paise > 0 {
                    total_due_paise += s.balance_due_paise;
                    unpaid_bill_count += 1;
                }
            }
        }

        Ok(CustomerDetail {
            customer,
            total_bills,
            total_spent_paise,
            total_paid_paise,
            total_due_paise,
            unpaid_bill_count,
            sales,
            payments,
            opening_payments,
        })
    }

    fn row_to_customer_payment(r: &rusqlite::Row<'_>) -> rusqlite::Result<CustomerPaymentRecord> {
        Ok(CustomerPaymentRecord {
            id: r.get(0)?,
            customer_id: r.get(1)?,
            amount_paise: r.get(2)?,
            payment_method: r.get(3)?,
            paid_at: r.get(4)?,
            notes: r.get(5)?,
            created_by: r.get(6)?,
            created_at: r.get(7)?,
            voided_at: r.get(8)?,
            void_reason: r.get(9)?,
            voided_by: r.get(10)?,
        })
    }

    /// Cash entered under an earlier date would be missing from the cashier's own drawer count.
    fn ensure_cashier_collects_today(user: &User, paid_at: &str, today: &str) -> PosResult<()> {
        if user.role.is_admin_or_above() || paid_at == today {
            return Ok(());
        }
        Err(PosError::Forbidden("Only administrators can record a payment under an earlier date".into()))
    }

    /// Money received against a customer's opening balance.
    pub fn record_customer_payment(&self, token: &str, req: RecordCustomerPaymentRequest) -> PosResult<Customer> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        if req.amount_paise <= 0 {
            return Err(PosError::Validation("Payment amount must be greater than zero".into()));
        }
        let method = req.payment_method.trim().to_ascii_lowercase();
        if !matches!(method.as_str(), "cash" | "upi" | "card" | "bank") {
            return Err(PosError::Validation(
                "Invalid payment method (use cash, upi, card, or bank)".into(),
            ));
        }
        let today = Self::today_str();
        let paid_at = if req.paid_at.trim().is_empty() {
            today.clone()
        } else {
            Self::validate_iso_date(&req.paid_at)?
        };
        if paid_at > today {
            return Err(PosError::Validation("Payment date cannot be in the future".into()));
        }
        Self::ensure_cashier_collects_today(&user, &paid_at, &today)?;
        let customer = Self::customer_by_id(&conn, req.customer_id)?;
        if paid_at < customer.opening_balance_date {
            return Err(PosError::Validation(format!(
                "Payment date ({}) cannot be earlier than the opening balance date ({})",
                paid_at, customer.opening_balance_date
            )));
        }
        Self::ensure_day_open(&conn, &paid_at)?;
        if customer.opening_due_paise <= 0 {
            return Err(PosError::Conflict("This customer has no opening balance due".into()));
        }
        if req.amount_paise > customer.opening_due_paise {
            return Err(PosError::Validation(format!(
                "Payment (Rs.{}) exceeds the opening balance due (Rs.{})",
                rs(req.amount_paise),
                rs(customer.opening_due_paise)
            )));
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO customer_payments (customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                customer.id,
                req.amount_paise,
                method,
                paid_at,
                req.notes.trim(),
                user.display_name,
                Self::now_str()
            ],
        )?;
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "CUSTOMER_PAYMENT",
            "customer",
            &customer.id.to_string(),
            &format!(
                "Collected Rs.{} via {} against the opening balance of '{}'",
                rs(req.amount_paise),
                method,
                customer.name
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::customer_by_id(&conn, customer.id)
    }

    pub fn void_customer_payment(&self, token: &str, req: VoidPaymentRequest) -> PosResult<Customer> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let reason = req.reason.trim().to_string();
        if reason.is_empty() {
            return Err(PosError::Validation("Void reason is required".into()));
        }
        let (customer_id, amount_paise, paid_at, voided_at): (i64, i64, String, String) = conn
            .query_row(
                "SELECT customer_id, amount_paise, paid_at, voided_at FROM customer_payments WHERE id = ?1",
                params![req.payment_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Customer payment not found".into()))?;
        if !voided_at.is_empty() {
            return Err(PosError::Conflict("Payment is already voided".into()));
        }
        Self::ensure_day_open(&conn, &paid_at)?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE customer_payments SET voided_at = ?1, void_reason = ?2, voided_by = ?3 WHERE id = ?4",
            params![Self::now_str(), reason, admin.display_name, req.payment_id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "CUSTOMER_PAYMENT_VOID",
            "customer",
            &customer_id.to_string(),
            &format!("Voided opening balance payment #{} (Rs.{}): {}", req.payment_id, rs(amount_paise), reason),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::customer_by_id(&conn, customer_id)
    }

    pub fn upsert_customer(&self, token: &str, req: UpsertCustomerRequest) -> PosResult<Customer> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(PosError::Validation("Customer name is required".into()));
        }
        let stored_gstin = Self::stored_gstin(&conn, "customers", req.id)?;
        let gstin = Self::validate_gstin(&req.gstin, &stored_gstin)?;
        let state_code = Self::validate_state_code(&req.state_code)?;
        Self::validate_gstin_state_match(&gstin, &state_code)?;
        let now = Self::now_str();
        let is_edit = req.id.is_some();
        let stored = match req.id {
            Some(cid) => {
                let c = Self::customer_by_id(&conn, cid)?;
                (c.opening_balance_paise, c.opening_balance_date, c.opening_balance_paise - c.opening_due_paise)
            }
            None => (0, String::new(), 0),
        };
        let opening = req.opening_balance_paise.unwrap_or(stored.0);
        let opening_date = match req.opening_balance_date.as_deref().map(str::trim) {
            None => stored.1.clone(),
            Some("") => String::new(),
            Some(d) => Self::validate_iso_date(d)?,
        };
        if opening != stored.0 || opening_date != stored.1 {
            if !user.role.is_admin_or_above() {
                return Err(PosError::Forbidden("Only administrators can set a customer's opening balance".into()));
            }
            Self::check_amount(opening, "Opening balance")?;
            if opening < 0 {
                return Err(PosError::Validation("Opening balance cannot be negative".into()));
            }
            if opening < stored.2 {
                return Err(PosError::Validation(format!(
                    "Opening balance cannot be less than the Rs.{} already collected against it",
                    rs(stored.2)
                )));
            }
            if opening_date > Self::today_str() {
                return Err(PosError::Validation("Opening balance date cannot be in the future".into()));
            }
        }
        let tx = conn.unchecked_transaction()?;
        let id = if let Some(cid) = req.id {
            let affected = tx.execute(
                "UPDATE customers SET name=?1, phone=?2, email=?3, gstin=?4, state_code=?5, address=?6,
                        opening_balance_paise=?8, opening_balance_date=?9 WHERE id=?7",
                params![
                    name,
                    req.phone.trim(),
                    req.email.trim(),
                    gstin,
                    state_code,
                    req.address.trim(),
                    cid,
                    opening,
                    opening_date
                ],
            )?;
            if affected == 0 {
                return Err(PosError::NotFound("Customer not found".into()));
            }
            cid
        } else {
            tx.execute(
                "INSERT INTO customers (name, phone, email, gstin, state_code, address, loyalty_points, total_spent_paise, created_at,
                                        opening_balance_paise, opening_balance_date)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7, ?8, ?9)",
                params![
                    name,
                    req.phone.trim(),
                    req.email.trim(),
                    gstin,
                    state_code,
                    req.address.trim(),
                    now,
                    opening,
                    opening_date
                ],
            )?;
            tx.last_insert_rowid()
        };
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            if is_edit { "CUSTOMER_UPDATE" } else { "CUSTOMER_CREATE" },
            "customer",
            &id.to_string(),
            &format!(
                "{} customer '{}'{}",
                if is_edit { "Updated" } else { "Created" },
                name,
                if opening != stored.0 {
                    format!(" (opening balance Rs.{} -> Rs.{})", rs(stored.0), rs(opening))
                } else {
                    String::new()
                }
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::customer_by_id(&conn, id)
    }

    pub fn delete_customer(&self, token: &str, customer_id: i64) -> PosResult<()> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let sale_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sales WHERE customer_id = ?1",
            params![customer_id],
            |r| r.get(0),
        )?;
        if sale_count > 0 {
            return Err(PosError::Conflict(format!(
                "Cannot delete customer linked to {} invoice(s). History must be preserved for GST accounting.",
                sale_count
            )));
        }
        let held_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM held_bills WHERE customer_id = ?1",
            params![customer_id],
            |r| r.get(0),
        )?;
        if held_count > 0 {
            return Err(PosError::Conflict(format!(
                "Cannot delete customer linked to {} parked (held) bill(s). Resume or discard them first.",
                held_count
            )));
        }
        let customer = Self::customer_by_id(&conn, customer_id)?;
        let name = customer.name;
        let opening_payments: i64 = conn.query_row(
            "SELECT COUNT(*) FROM customer_payments WHERE customer_id = ?1",
            params![customer_id],
            |r| r.get(0),
        )?;
        if opening_payments > 0 {
            return Err(PosError::Conflict(
                "Cannot delete a customer with payments on record. The history must be kept.".into(),
            ));
        }
        if customer.opening_due_paise > 0 {
            return Err(PosError::Conflict(format!(
                "This customer still owes an opening balance of Rs.{}. Set it to 0 first if it is not due.",
                rs(customer.opening_due_paise)
            )));
        }
        let tx = conn.unchecked_transaction()?;
        let affected = tx.execute("DELETE FROM customers WHERE id = ?1", params![customer_id])?;
        if affected == 0 {
            return Err(PosError::NotFound("Customer not found".into()));
        }
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "CUSTOMER_DELETE",
            "customer",
            &customer_id.to_string(),
            &format!("Deleted customer '{}'", name),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Quoting, Checkout, Sales & Refunds
    // -------------------------------------------------------------------------

    fn build_quote_internal(
        conn: &Connection,
        items: &[CartLineInput],
        supply_type: &SupplyType,
        discount_type: &DiscountType,
        discount_value: f64,
        tax_inclusive_override: Option<bool>,
        no_gst: bool,
        round_off: Option<bool>,
    ) -> PosResult<(SaleQuote, Vec<Product>)> {
        let settings = Self::load_settings(conn)?;
        let tax_inclusive = tax_inclusive_override.unwrap_or(settings.tax_inclusive);
        let mut products = Vec::with_capacity(items.len());
        for item in items {
            let p = conn
                .query_row(
                    "SELECT id, sku, barcode, name, category, hsn_code, unit, price_paise, cost_paise,
                            gst_rate_bps, stock_qty, low_stock_threshold, active, updated_at
                     FROM products WHERE id = ?1 AND active = 1",
                    params![item.product_id],
                    Self::row_to_product,
                )
                .optional()?
                .ok_or_else(|| {
                    PosError::NotFound(format!("Product ID {} not found", item.product_id))
                })?;
            products.push(p);
        }
        let quote_products: Vec<Product> = if no_gst {
            products
                .iter()
                .map(|p| {
                    let mut cp = p.clone();
                    cp.gst_rate_bps = 0;
                    cp
                })
                .collect()
        } else {
            products.clone()
        };
        let pricing_lines: Vec<PricingLine<'_>> = items
            .iter()
            .zip(quote_products.iter())
            .map(|(inp, prod)| PricingLine {
                product: prod,
                qty: inp.qty,
                unit_price_paise: inp.unit_price_paise.unwrap_or(prod.price_paise),
                line_discount_paise: inp.line_discount_paise,
            })
            .collect();
        let mut quote = compute_quote(
            &pricing_lines,
            supply_type,
            discount_type,
            discount_value,
            tax_inclusive,
            round_off.unwrap_or(settings.round_off),
        )?;
        if no_gst {
            quote.no_gst = true;
            quote.hsn_summary.clear();
        }
        Ok((quote, products))
    }

    pub fn quote_sale(&self, token: &str, req: QuoteRequest) -> PosResult<SaleQuote> {
        let conn = self.lock();
        let _user = Self::require_user(&conn, token)?;
        let (quote, _) = Self::build_quote_internal(
            &conn,
            &req.items,
            &req.supply_type,
            &req.discount_type,
            req.discount_value,
            req.tax_inclusive,
            req.no_gst,
            req.round_off,
        )?;
        Ok(quote)
    }

    fn ensure_price_override_allowed(
        user: &User,
        items: &[CartLineInput],
        products: &[Product],
    ) -> PosResult<()> {
        if user.role.is_admin_or_above() {
            return Ok(());
        }
        for (inp, prod) in items.iter().zip(products.iter()) {
            if let Some(override_p) = inp.unit_price_paise {
                if override_p != prod.price_paise {
                    return Err(PosError::Forbidden(format!(
                        "Only administrators can override the price of '{}'",
                        prod.name
                    )));
                }
            }
        }
        Ok(())
    }

    /// Limits the owner has set on what a cashier may take off a bill. `billed_as` holds the GST
    /// choices of the bill being edited, which a cashier may keep.
    fn ensure_within_cashier_limits(
        user: &User,
        settings: &StoreSettings,
        quote: &SaleQuote,
        billed_as: Option<(bool, bool)>,
    ) -> PosResult<()> {
        if user.role.is_admin_or_above() {
            return Ok(());
        }
        let limit = settings.cashier_max_discount_percent;
        let list_price: i64 = quote.lines.iter().map(|l| l.gross_paise).sum();
        let given = quote.line_discount_total_paise + quote.bill_discount_paise;
        // Half a rupee of tolerance, for a discount typed as a rounded amount.
        if limit < 100.0 && given as f64 > list_price as f64 * limit / 100.0 + 50.0 {
            return Err(PosError::Forbidden(format!(
                "Cashiers can give up to {}% discount. Ask an administrator to make this bill",
                limit
            )));
        }
        let choice = (quote.no_gst, quote.tax_inclusive);
        if !settings.cashier_can_change_gst
            && choice != (false, settings.tax_inclusive)
            && Some(choice) != billed_as
        {
            return Err(PosError::Forbidden(
                "Only administrators can change the GST options of a bill".into(),
            ));
        }
        Ok(())
    }

    fn ensure_stock_available(
        settings: &StoreSettings,
        items: &[CartLineInput],
        products: &[Product],
        credited_back: &HashMap<i64, f64>,
    ) -> PosResult<()> {
        if settings.allow_negative_stock {
            return Ok(());
        }
        let mut needed: HashMap<i64, f64> = HashMap::new();
        let mut by_id: HashMap<i64, &Product> = HashMap::new();
        for (inp, prod) in items.iter().zip(products.iter()) {
            *needed.entry(prod.id).or_insert(0.0) += inp.qty;
            by_id.insert(prod.id, prod);
        }
        for (pid, req_qty) in needed {
            let prod = by_id[&pid];
            let avail = prod.stock_qty + credited_back.get(&pid).copied().unwrap_or(0.0);
            if req_qty > avail + 1e-6 {
                return Err(PosError::Validation(format!(
                    "Insufficient stock for '{}' (available: {}, requested: {})",
                    prod.name,
                    ((avail * 1000.0).round() / 1000.0),
                    ((req_qty * 1000.0).round() / 1000.0)
                )));
            }
        }
        Ok(())
    }

    /// Longest bill number that GST rules allow (CGST Rule 46).
    const MAX_INVOICE_NO_LEN: usize = 16;

    fn next_invoice_no(conn: &Connection, prefix: &str) -> PosResult<String> {
        let clean_prefix = if prefix.trim().is_empty() { "INV" } else { prefix.trim() };
        // A long prefix leaves no room for a 4-digit year, so its bills use 2 digits.
        let mut number = String::new();
        for year in ["%Y", "%y"] {
            let stem = format!("{}-{}-", clean_prefix, Local::now().format(year));
            let last_seq: i64 = conn.query_row(
                "SELECT COALESCE(MAX(CAST(SUBSTR(invoice_no, ?1) AS INTEGER)), 0)
                 FROM sales WHERE invoice_no LIKE ?2 ESCAPE '\\'",
                params![stem.len() as i64 + 1, format!("{}%", Self::escape_like(&stem))],
                |r| r.get(0),
            )?;
            number = format!("{}{:04}", stem, last_seq + 1);
            if number.len() <= Self::MAX_INVOICE_NO_LEN {
                break;
            }
        }
        Ok(number)
    }

    fn next_credit_note_no(conn: &Connection) -> PosResult<String> {
        let year = Local::now().format("%Y").to_string();
        let stem = format!("CN-{}-", year);
        let pattern = format!("{}%", Self::escape_like(&stem));
        let start_idx = stem.len() as i64 + 1;
        let last_seq: i64 = conn.query_row(
            "SELECT COALESCE(MAX(CAST(SUBSTR(credit_note_no, ?1) AS INTEGER)), 0)
             FROM credit_notes WHERE credit_note_no LIKE ?2 ESCAPE '\\'",
            params![start_idx, pattern],
            |r| r.get(0),
        )?;
        Ok(format!("{}{:04}", stem, last_seq + 1))
    }

    /// Validates an optional backdated invoice date (YYYY-MM-DD):
    /// must be <= today and >= today minus 3 calendar months.
    /// Returns (effective_created_at, is_backdated).
    fn resolve_invoice_timestamp(invoice_date: Option<&str>) -> PosResult<(String, bool)> {
        let now_dt = Local::now();
        let today = now_dt.date_naive();
        let Some(raw) = invoice_date.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            return Ok((now_dt.format("%Y-%m-%d %H:%M:%S").to_string(), false));
        };
        let valid_str = Self::validate_iso_date(raw)?;
        let parsed = chrono::NaiveDate::parse_from_str(&valid_str, "%Y-%m-%d")
            .map_err(|_| PosError::Validation("Invalid invoice date format (use YYYY-MM-DD)".into()))?;
        if parsed > today {
            return Err(PosError::Validation(
                "Invoice date cannot be in the future".into(),
            ));
        }
        let earliest = today
            .checked_sub_months(chrono::Months::new(3))
            .unwrap_or(today - chrono::Duration::days(90));
        if parsed < earliest {
            return Err(PosError::Validation(format!(
                "Backdated invoice date cannot be older than 3 months (earliest allowed: {})",
                earliest.format("%Y-%m-%d")
            )));
        }
        if parsed == today {
            Ok((now_dt.format("%Y-%m-%d %H:%M:%S").to_string(), false))
        } else {
            let hms = now_dt.format("%H:%M:%S").to_string();
            Ok((format!("{} {}", valid_str, hms), true))
        }
    }

    fn is_day_closed(conn: &Connection, date_yyyy_mm_dd: &str) -> PosResult<bool> {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM day_closes WHERE business_date = ?1",
            params![date_yyyy_mm_dd],
            |r| r.get(0),
        )?;
        Ok(count > 0)
    }

    fn ensure_day_open(conn: &Connection, date_yyyy_mm_dd: &str) -> PosResult<()> {
        if Self::is_day_closed(conn, date_yyyy_mm_dd)? {
            return Err(PosError::Conflict(format!(
                "Business day {} is closed (Z-report finalized). Changes are locked.",
                date_yyyy_mm_dd
            )));
        }
        Ok(())
    }

    /// Resolves payment amounts and returns:
    /// (method, cash_p, upi_p, card_p, bank_p, tendered_p, change_p, paid_amount_p, balance_due_p, payment_status)
    fn resolve_payment_amounts(
        payment_method: &str,
        total: i64,
        cash_paise: i64,
        upi_paise: i64,
        card_paise: i64,
        tendered_paise: i64,
    ) -> PosResult<PaymentResolution> {
        Self::check_amount(tendered_paise, "Cash tendered")?;
        let method = payment_method.trim().to_ascii_lowercase();
        let (c, u, cd, bk, tend, chg, paid, bal, pstatus) = match method.as_str() {
            "cash" => {
                if tendered_paise < 0 {
                    return Err(PosError::Validation(
                        "Cash tendered cannot be negative".into(),
                    ));
                }
                let tend = if tendered_paise > 0 {
                    tendered_paise
                } else {
                    total
                };
                if tend < total {
                    return Err(PosError::Validation(
                        "Cash tendered is less than grand total".into(),
                    ));
                }
                (total, 0, 0, 0, tend, tend - total, total, 0, "paid")
            }
            "upi" => (0, total, 0, 0, total, 0, total, 0, "paid"),
            "card" => (0, 0, total, 0, total, 0, total, 0, "paid"),
            "bank" => (0, 0, 0, total, total, 0, total, 0, "paid"),
            "split" => {
                if cash_paise < 0 || upi_paise < 0 || card_paise < 0 {
                    return Err(PosError::Validation(
                        "Split payment amounts cannot be negative".into(),
                    ));
                }
                let sum = cash_paise
                    .checked_add(upi_paise)
                    .and_then(|v| v.checked_add(card_paise))
                    .ok_or_else(|| PosError::Validation("Split payment overflow".into()))?;
                if sum != total {
                    return Err(PosError::Validation(format!(
                        "Split payments ({}) must equal grand total ({})",
                        rs(sum),
                        rs(total)
                    )));
                }
                (cash_paise, upi_paise, card_paise, 0, total, 0, total, 0, "paid")
            }
            "credit" => {
                if total <= 0 {
                    return Err(PosError::Validation(
                        "Credit bill total must be greater than zero".into(),
                    ));
                }
                (0, 0, 0, 0, 0, 0, 0, total, "unpaid")
            }
            "partial" => {
                if cash_paise < 0 || upi_paise < 0 || card_paise < 0 {
                    return Err(PosError::Validation(
                        "Partial payment amounts cannot be negative".into(),
                    ));
                }
                let paid = cash_paise
                    .checked_add(upi_paise)
                    .and_then(|v| v.checked_add(card_paise))
                    .ok_or_else(|| PosError::Validation("Partial payment overflow".into()))?;
                if paid <= 0 {
                    return Err(PosError::Validation(
                        "Enter an initial paid amount greater than zero (or choose Pay Later / Unpaid)".into(),
                    ));
                }
                if paid >= total {
                    return Err(PosError::Validation(
                        "Initial paid amount covers the full bill; use Cash/UPI/Card/Split instead".into(),
                    ));
                }
                (cash_paise, upi_paise, card_paise, 0, paid, 0, paid, total - paid, "partial")
            }
            _ => {
                return Err(PosError::Validation(
                    "Invalid payment method (use cash, upi, card, bank, split, partial, or credit)".into(),
                ));
            }
        };
        Ok((method, c, u, cd, bk, tend, chg, paid, bal, pstatus.to_string()))
    }

    fn resolve_customer_snapshot(
        conn: &Connection,
        customer_id: Option<i64>,
    ) -> PosResult<(String, String, String)> {
        if let Some(cid) = customer_id {
            conn.query_row(
                "SELECT name, phone, gstin FROM customers WHERE id = ?1",
                params![cid],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Selected customer not found".into()))
        } else {
            Ok(("Walk-in Customer".into(), String::new(), String::new()))
        }
    }

    pub fn checkout(&self, token: &str, req: CheckoutRequest) -> PosResult<SaleRecord> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let settings = Self::load_settings(&conn)?;

        // Idempotency: return existing invoice if client retries with the same client_request_id.
        let req_id_opt: Option<String> = req
            .client_request_id
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(80).collect());
        if let Some(ref rid) = req_id_opt {
            if let Some(existing_id) = conn
                .query_row(
                    "SELECT id FROM sales WHERE client_request_id = ?1 LIMIT 1",
                    params![rid],
                    |r| r.get::<_, i64>(0),
                )
                .optional()?
            {
                return Self::fetch_sale_by_id(&conn, existing_id);
            }
        }

        let (effective_created_at, is_backdated) =
            Self::resolve_invoice_timestamp(req.invoice_date.as_deref())?;
        if is_backdated && !user.role.is_admin_or_above() {
            return Err(PosError::Forbidden(
                "Only Store Admin or Super Admin can create backdated invoices".into(),
            ));
        }
        let bill_date = &effective_created_at[..10];
        Self::ensure_day_open(&conn, bill_date)?;

        let (quote, products) = Self::build_quote_internal(
            &conn,
            &req.items,
            &req.supply_type,
            &req.discount_type,
            req.discount_value,
            req.tax_inclusive,
            req.no_gst,
            req.round_off,
        )?;
        Self::ensure_price_override_allowed(&user, &req.items, &products)?;
        Self::ensure_within_cashier_limits(&user, &settings, &quote, None)?;
        Self::ensure_stock_available(&settings, &req.items, &products, &HashMap::new())?;

        let total = quote.grand_total_paise;
        let (method, cash_p, upi_p, card_p, bank_p, tendered_p, change_p, paid_p, bal_p, pay_status) =
            Self::resolve_payment_amounts(
                &req.payment_method,
                total,
                req.cash_paise,
                req.upi_paise,
                req.card_paise,
                req.tendered_paise,
            )?;
        if bal_p > 0 && req.customer_id.is_none() {
            return Err(PosError::Validation(
                "Please select or add a customer for unpaid / partial credit bills".into(),
            ));
        }
        let (cust_name, cust_phone, cust_gstin) =
            Self::resolve_customer_snapshot(&conn, req.customer_id)?;
        let stored_discount_value = match req.discount_type {
            DiscountType::None => 0.0,
            DiscountType::Flat => quote.bill_discount_paise as f64 / 100.0,
            DiscountType::Percent => req.discount_value,
        };

        let tx = conn.unchecked_transaction()?;
        let invoice_no = Self::next_invoice_no(&tx, &settings.invoice_prefix)?;
        let now = Self::now_str();
        let bill_notes = if is_backdated {
            let tag = format!("[Backdated: {}]", bill_date);
            if req.notes.trim().is_empty() {
                tag
            } else {
                format!("{} {}", req.notes.trim(), tag)
            }
        } else {
            req.notes.trim().to_string()
        };

        if let Some(hid) = req.held_bill_id {
            let deleted = tx.execute("DELETE FROM held_bills WHERE id = ?1", params![hid])?;
            if deleted == 0 {
                return Err(PosError::Conflict(
                    "This held bill was already billed or discarded by another user".into(),
                ));
            }
        }

        tx.execute(
            "INSERT INTO sales (
                invoice_no, customer_id, customer_name, customer_phone, customer_gstin,
                cashier_id, cashier_name, supply_type, tax_inclusive, no_gst,
                subtotal_paise, discount_paise, taxable_paise,
                cgst_paise, sgst_paise, igst_paise, total_tax_paise,
                round_off_paise, grand_total_paise,
                payment_method, cash_paise, upi_paise, card_paise, bank_paise, tendered_paise, change_paise,
                paid_amount_paise, balance_due_paise, payment_status,
                discount_type, discount_value, notes, status, client_request_id, created_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9, ?34,
                ?10, ?11, ?12,
                ?13, ?14, ?15, ?16,
                ?17, ?18,
                ?19, ?20, ?21, ?22, ?23, ?24, ?25,
                ?26, ?27, ?28,
                ?29, ?30, ?31, 'completed', ?32, ?33
            )",
            params![
                invoice_no,
                req.customer_id,
                cust_name,
                cust_phone,
                cust_gstin,
                user.id,
                user.display_name,
                quote.supply_type.as_str(),
                if quote.tax_inclusive { 1 } else { 0 },
                quote.subtotal_paise,
                quote.discount_paise,
                quote.taxable_paise,
                quote.cgst_paise,
                quote.sgst_paise,
                quote.igst_paise,
                quote.total_tax_paise,
                quote.round_off_paise,
                quote.grand_total_paise,
                method,
                cash_p,
                upi_p,
                card_p,
                bank_p,
                tendered_p,
                change_p,
                paid_p,
                bal_p,
                pay_status,
                req.discount_type.as_str(),
                stored_discount_value,
                bill_notes,
                req_id_opt,
                effective_created_at,
                if quote.no_gst { 1 } else { 0 },
            ],
        )?;
        let sale_id = tx.last_insert_rowid();

        for (amt, mname) in [
            (cash_p, "cash"),
            (upi_p, "upi"),
            (card_p, "card"),
            (bank_p, "bank"),
        ] {
            if amt > 0 {
                tx.execute(
                    "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, kind, paid_at, notes, created_by, created_at)
                     VALUES (?1, ?2, ?3, ?4, 'payment', ?5, 'Initial bill payment', ?6, ?7)",
                    params![sale_id, req.customer_id, amt, mname, bill_date, user.display_name, now],
                )?;
            }
        }

        let cost_by_product: HashMap<i64, i64> = products.iter().map(|p| (p.id, p.cost_paise)).collect();
        for line in &quote.lines {
            tx.execute(
                "INSERT INTO sale_items (
                    sale_id, product_id, sku, name, hsn_code, unit, qty, returned_qty,
                    unit_price_paise, line_discount_paise, raw_line_discount_paise,
                    bill_discount_share_paise, gst_rate_bps,
                    taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise, cost_paise
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,0,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
                params![
                    sale_id,
                    line.product_id,
                    line.sku,
                    line.name,
                    line.hsn_code,
                    line.unit,
                    line.qty,
                    line.unit_price_paise,
                    line.line_discount_paise + line.bill_discount_share_paise,
                    line.line_discount_paise,
                    line.bill_discount_share_paise,
                    line.gst_rate_bps,
                    line.taxable_paise,
                    line.cgst_paise,
                    line.sgst_paise,
                    line.igst_paise,
                    line.total_paise,
                    cost_by_product.get(&line.product_id)
                ],
            )?;
            tx.execute(
                "UPDATE products SET stock_qty = ROUND(stock_qty - ?1, 3), updated_at = ?2 WHERE id = ?3",
                params![line.qty, now, line.product_id],
            )?;
            tx.execute(
                "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                 VALUES (?1, ?2, 'Sale', ?3, ?4, ?5)",
                params![line.product_id, -line.qty, invoice_no, user.display_name, now],
            )?;
        }

        if let Some(cid) = req.customer_id {
            tx.execute(
                "UPDATE customers SET total_spent_paise = total_spent_paise + ?1 WHERE id = ?2",
                params![total, cid],
            )?;
        }

        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            if is_backdated { "SALE_BACKDATED" } else { "SALE_CREATE" },
            "sale",
            &invoice_no,
            &format!(
                "Created invoice {} total=Rs.{} paid=Rs.{} due=Rs.{} method={} date={}",
                invoice_no,
                rs(total),
                rs(paid_p),
                rs(bal_p),
                method,
                bill_date
            ),
        );

        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_sale_by_id(&conn, sale_id)
    }

    fn fetch_sale_by_id(conn: &Connection, sale_id: i64) -> PosResult<SaleRecord> {
        let mut sale = conn
            .query_row(
                "SELECT s.id, s.invoice_no, s.customer_id, s.customer_name, s.customer_phone, s.customer_gstin,
                        s.cashier_id, s.cashier_name, s.supply_type, s.tax_inclusive,
                        s.subtotal_paise, s.discount_paise, s.taxable_paise,
                        s.cgst_paise, s.sgst_paise, s.igst_paise, s.total_tax_paise,
                        s.round_off_paise, s.grand_total_paise,
                        s.payment_method, s.cash_paise, s.upi_paise, s.card_paise, COALESCE(s.bank_paise, 0),
                        s.tendered_paise, s.change_paise,
                        s.discount_type, s.discount_value, s.notes, s.status,
                        s.credit_note_no, s.refunded_at, s.refunded_by, s.refund_method,
                        COALESCE(s.refunded_cash_paise, 0),
                        COALESCE(s.paid_amount_paise, s.grand_total_paise),
                        COALESCE(s.balance_due_paise, 0),
                        COALESCE(s.payment_status, 'paid'),
                        s.voided_at, s.voided_by, s.void_reason,
                        (SELECT r.invoice_no FROM sales r WHERE r.repurchased_from_id = s.id LIMIT 1),
                        s.created_at,
                        COALESCE(s.no_gst, 0)
                 FROM sales s WHERE s.id = ?1",
                params![sale_id],
                |r| {
                    let rep_inv: Option<String> = r.get(41)?;
                    let is_repurchased = rep_inv.is_some();
                    Ok(SaleRecord {
                        id: r.get(0)?,
                        invoice_no: r.get(1)?,
                        customer_id: r.get(2)?,
                        customer_name: r.get(3)?,
                        customer_phone: r.get(4)?,
                        customer_gstin: r.get(5)?,
                        cashier_id: r.get(6)?,
                        cashier_name: r.get(7)?,
                        supply_type: SupplyType::from_db(&r.get::<_, String>(8)?),
                        tax_inclusive: r.get::<_, i64>(9)? != 0,
                        no_gst: r.get::<_, i64>(43)? != 0,
                        subtotal_paise: r.get(10)?,
                        discount_paise: r.get(11)?,
                        taxable_paise: r.get(12)?,
                        cgst_paise: r.get(13)?,
                        sgst_paise: r.get(14)?,
                        igst_paise: r.get(15)?,
                        total_tax_paise: r.get(16)?,
                        round_off_paise: r.get(17)?,
                        grand_total_paise: r.get(18)?,
                        payment_method: r.get(19)?,
                        cash_paise: r.get(20)?,
                        upi_paise: r.get(21)?,
                        card_paise: r.get(22)?,
                        bank_paise: r.get(23)?,
                        tendered_paise: r.get(24)?,
                        change_paise: r.get(25)?,
                        discount_type: DiscountType::from_db(&r.get::<_, String>(26)?),
                        discount_value: r.get(27)?,
                        notes: r.get(28)?,
                        status: r.get(29)?,
                        credit_note_no: r.get(30)?,
                        refunded_at: r.get(31)?,
                        refunded_by: r.get(32)?,
                        refund_method: r.get(33)?,
                        refunded_cash_paise: r.get(34)?,
                        paid_amount_paise: r.get(35)?,
                        balance_due_paise: r.get(36)?,
                        payment_status: r.get(37)?,
                        voided_at: r.get(38)?,
                        voided_by: r.get(39)?,
                        void_reason: r.get(40)?,
                        is_repurchased,
                        repurchased_invoice_no: rep_inv,
                        created_at: r.get(42)?,
                        items: Vec::new(),
                        hsn_summary: Vec::new(),
                    })
                },
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Sale not found".into()))?;

        let mut stmt = conn.prepare(
            "SELECT id, product_id, sku, name, hsn_code, unit, qty, COALESCE(returned_qty, 0),
                    unit_price_paise, line_discount_paise, COALESCE(raw_line_discount_paise, 0),
                    COALESCE(bill_discount_share_paise, 0),
                    gst_rate_bps, taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise
             FROM sale_items WHERE sale_id = ?1 ORDER BY id ASC",
        )?;
        let items = stmt
            .query_map(params![sale_id], |r| {
                Ok(SaleItemRecord {
                    id: r.get(0)?,
                    product_id: r.get(1)?,
                    sku: r.get(2)?,
                    name: r.get(3)?,
                    hsn_code: r.get(4)?,
                    unit: r.get(5)?,
                    qty: r.get(6)?,
                    returned_qty: r.get(7)?,
                    unit_price_paise: r.get(8)?,
                    line_discount_paise: r.get(9)?,
                    raw_line_discount_paise: r.get(10)?,
                    bill_discount_share_paise: r.get(11)?,
                    gst_rate_bps: r.get(12)?,
                    taxable_paise: r.get(13)?,
                    cgst_paise: r.get(14)?,
                    sgst_paise: r.get(15)?,
                    igst_paise: r.get(16)?,
                    total_paise: r.get(17)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut hsn_map: BTreeMap<(String, i32), HsnSummaryRow> = BTreeMap::new();
        for it in &items {
            let key = (
                if it.hsn_code.trim().is_empty() {
                    "N/A".to_string()
                } else {
                    it.hsn_code.trim().to_string()
                },
                it.gst_rate_bps,
            );
            let e = hsn_map.entry(key.clone()).or_insert(HsnSummaryRow {
                hsn_code: key.0,
                gst_rate_bps: key.1,
                total_qty: 0.0,
                taxable_paise: 0,
                cgst_paise: 0,
                sgst_paise: 0,
                igst_paise: 0,
                total_tax_paise: 0,
            });
            e.total_qty = ((e.total_qty + it.qty) * 1000.0).round() / 1000.0;
            e.taxable_paise += it.taxable_paise;
            e.cgst_paise += it.cgst_paise;
            e.sgst_paise += it.sgst_paise;
            e.igst_paise += it.igst_paise;
            e.total_tax_paise += it.cgst_paise + it.sgst_paise + it.igst_paise;
        }
        sale.items = items;
        sale.hsn_summary = hsn_map.into_values().collect();
        Ok(sale)
    }

    fn is_within_one_hour(created_at: &str) -> bool {
        let Ok(dt) = chrono::NaiveDateTime::parse_from_str(created_at.trim(), "%Y-%m-%d %H:%M:%S") else {
            return false;
        };
        let now = Local::now().naive_local();
        let diff = (now - dt).num_seconds();
        (0..=3600).contains(&diff)
    }

    fn ensure_sale_access(user: &User, sale: &SaleRecord, action: &str) -> PosResult<()> {
        if user.role.is_admin_or_above() {
            return Ok(());
        }
        if sale.cashier_id != Some(user.id) {
            return Err(PosError::Forbidden(format!(
                "Cashiers can only {} their own bills",
                action
            )));
        }
        if !Self::is_within_one_hour(&sale.created_at) {
            return Err(PosError::Forbidden(format!(
                "Cashiers can only {} bills within 1 hour of creation",
                action
            )));
        }
        Ok(())
    }

    pub fn get_sale(&self, token: &str, sale_id: i64) -> PosResult<SaleRecord> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let sale = Self::fetch_sale_by_id(&conn, sale_id)?;
        Self::ensure_sale_access(&user, &sale, "view")?;
        Ok(sale)
    }

    pub fn list_sales(
        &self,
        token: &str,
        search: Option<&str>,
        from_date: Option<&str>,
        to_date: Option<&str>,
        limit: i64,
    ) -> PosResult<Vec<SaleSummary>> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let (from_ok, to_ok) = Self::validate_date_range(from_date, to_date)?;

        let mut sql = String::from(
            "SELECT s.id, s.invoice_no, s.customer_name, s.cashier_name,
                    (SELECT COUNT(*) FROM sale_items si WHERE si.sale_id = s.id) AS item_count,
                    s.grand_total_paise, s.total_tax_paise, s.payment_method,
                    COALESCE(s.paid_amount_paise, s.grand_total_paise),
                    COALESCE(s.balance_due_paise, 0),
                    COALESCE(s.payment_status, 'paid'),
                    s.status, s.created_at, s.cashier_id,
                    (SELECT r.invoice_no FROM sales r WHERE r.repurchased_from_id = s.id LIMIT 1) AS repurchased_inv
             FROM sales s WHERE 1=1",
        );
        let mut args: Vec<String> = Vec::new();
        if user.role == UserRole::Cashier {
            let cutoff = (Local::now().naive_local() - chrono::Duration::seconds(3600))
                .format("%Y-%m-%d %H:%M:%S")
                .to_string();
            sql.push_str(" AND s.cashier_id = ? AND s.created_at >= ?");
            args.push(user.id.to_string());
            args.push(cutoff);
        }
        if let Some(f) = from_ok {
            sql.push_str(" AND SUBSTR(s.created_at, 1, 10) >= ?");
            args.push(f);
        }
        if let Some(t) = to_ok {
            sql.push_str(" AND SUBSTR(s.created_at, 1, 10) <= ?");
            args.push(t);
        }
        if let Some(q) = search.filter(|s| !s.trim().is_empty()) {
            let pat = format!("%{}%", Self::escape_like(q.trim()));
            sql.push_str(" AND (s.invoice_no LIKE ? ESCAPE '\\' OR s.customer_name LIKE ? ESCAPE '\\' OR s.customer_phone LIKE ? ESCAPE '\\')");
            args.push(pat.clone());
            args.push(pat.clone());
            args.push(pat);
        }
        sql.push_str(&format!(" ORDER BY s.id DESC LIMIT {}", limit.clamp(1, 50_000)));

        let is_admin = user.role.is_admin_or_above();
        let uid = user.id;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            let status: String = r.get(11)?;
            let created_at: String = r.get(12)?;
            let cashier_id: Option<i64> = r.get(13)?;
            let repurchased_invoice_no: Option<String> = r.get(14)?;
            let editable = status == "completed"
                && (is_admin || (cashier_id == Some(uid) && Self::is_within_one_hour(&created_at)));
            Ok(SaleSummary {
                id: r.get(0)?,
                invoice_no: r.get(1)?,
                customer_name: r.get(2)?,
                cashier_name: r.get(3)?,
                item_count: r.get(4)?,
                grand_total_paise: r.get(5)?,
                total_tax_paise: r.get(6)?,
                payment_method: r.get(7)?,
                paid_amount_paise: r.get(8)?,
                balance_due_paise: r.get(9)?,
                payment_status: r.get(10)?,
                status,
                created_at,
                editable,
                repurchased_invoice_no,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn update_sale(&self, token: &str, req: UpdateSaleRequest) -> PosResult<SaleRecord> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        let existing = Self::fetch_sale_by_id(&conn, req.id)?;
        if existing.status != "completed" {
            return Err(PosError::Conflict("Only completed bills can be edited".into()));
        }
        Self::ensure_sale_access(&user, &existing, "edit")?;
        Self::ensure_day_open(&conn, &existing.created_at[..10])?;

        // Refuse editing bills that already have partial returns or post-creation installment payments.
        let ret_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sale_returns WHERE sale_id = ?1",
            params![existing.id],
            |r| r.get(0),
        )?;
        if ret_count > 0 {
            return Err(PosError::Conflict(
                "Cannot edit an invoice that already has partial item returns recorded.".into(),
            ));
        }
        let extra_pay_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sale_payments
             WHERE sale_id = ?1
               AND COALESCE(voided_at, '') = ''
               AND (kind != 'payment' OR notes NOT IN ('Initial bill payment', 'Updated bill payment', 'Repurchase payment'))",
            params![existing.id],
            |r| r.get(0),
        )?;
        if extra_pay_count > 0 {
            return Err(PosError::Conflict(
                "Cannot edit an invoice after installment payments have been collected. Refund and re-bill instead.".into(),
            ));
        }

        let (quote, products) = Self::build_quote_internal(
            &conn,
            &req.items,
            &req.supply_type,
            &req.discount_type,
            req.discount_value,
            req.tax_inclusive,
            req.no_gst,
            req.round_off.or(existing.was_rounded()),
        )?;
        Self::ensure_price_override_allowed(&user, &req.items, &products)?;
        Self::ensure_within_cashier_limits(&user, &settings, &quote, Some((existing.no_gst, existing.tax_inclusive)))?;
        let mut credited_back: HashMap<i64, f64> = HashMap::new();
        for old_it in &existing.items {
            if let Some(pid) = old_it.product_id {
                *credited_back.entry(pid).or_insert(0.0) += old_it.qty;
            }
        }
        Self::ensure_stock_available(&settings, &req.items, &products, &credited_back)?;

        let total = quote.grand_total_paise;
        let (method, cash_p, upi_p, card_p, bank_p, tendered_p, change_p, paid_p, bal_p, pay_status) =
            Self::resolve_payment_amounts(
                &req.payment_method,
                total,
                req.cash_paise,
                req.upi_paise,
                req.card_paise,
                req.tendered_paise,
            )?;
        if bal_p > 0 && req.customer_id.is_none() {
            return Err(PosError::Validation(
                "Please select a customer for unpaid / partial credit bills".into(),
            ));
        }
        let (cust_name, cust_phone, cust_gstin) =
            Self::resolve_customer_snapshot(&conn, req.customer_id)?;
        let stored_discount_value = match req.discount_type {
            DiscountType::None => 0.0,
            DiscountType::Flat => quote.bill_discount_paise as f64 / 100.0,
            DiscountType::Percent => req.discount_value,
        };

        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;

        // Reverse old bill stock & customer spent atomically
        for old_item in &existing.items {
            if let Some(pid) = old_item.product_id {
                tx.execute(
                    "UPDATE products SET stock_qty = ROUND(stock_qty + ?1, 3), updated_at = ?2 WHERE id = ?3",
                    params![old_item.qty, now, pid],
                )?;
                tx.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Bill Edit Reverse', ?3, ?4, ?5)",
                    params![pid, old_item.qty, existing.invoice_no, user.display_name, now],
                )?;
            }
        }
        if let Some(old_cid) = existing.customer_id {
            tx.execute(
                "UPDATE customers
                 SET total_spent_paise = MAX(0, total_spent_paise - ?1)
                 WHERE id = ?2",
                params![existing.grand_total_paise, old_cid],
            )?;
        }

        let edit_tag = format!("[Edited by {} at {}]", user.display_name, now);
        let base_notes = req.notes.trim();
        let updated_notes = if base_notes.is_empty() {
            if existing.notes.trim().is_empty() {
                edit_tag
            } else {
                format!("{} {}", existing.notes.trim(), edit_tag)
            }
        } else {
            format!("{} {}", base_notes, edit_tag)
        };

        tx.execute(
            "UPDATE sales SET
                customer_id=?1, customer_name=?2, customer_phone=?3, customer_gstin=?4,
                supply_type=?5, tax_inclusive=?6, no_gst=?30,
                subtotal_paise=?7, discount_paise=?8, taxable_paise=?9,
                cgst_paise=?10, sgst_paise=?11, igst_paise=?12, total_tax_paise=?13,
                round_off_paise=?14, grand_total_paise=?15,
                payment_method=?16, cash_paise=?17, upi_paise=?18, card_paise=?19, bank_paise=?20,
                tendered_paise=?21, change_paise=?22,
                paid_amount_paise=?23, balance_due_paise=?24, payment_status=?25,
                discount_type=?26, discount_value=?27, notes=?28
             WHERE id=?29",
            params![
                req.customer_id,
                cust_name,
                cust_phone,
                cust_gstin,
                quote.supply_type.as_str(),
                if quote.tax_inclusive { 1 } else { 0 },
                quote.subtotal_paise,
                quote.discount_paise,
                quote.taxable_paise,
                quote.cgst_paise,
                quote.sgst_paise,
                quote.igst_paise,
                quote.total_tax_paise,
                quote.round_off_paise,
                quote.grand_total_paise,
                method,
                cash_p,
                upi_p,
                card_p,
                bank_p,
                tendered_p,
                change_p,
                paid_p,
                bal_p,
                pay_status,
                req.discount_type.as_str(),
                stored_discount_value,
                updated_notes,
                req.id,
                if quote.no_gst { 1 } else { 0 },
            ],
        )?;

        // An item that stays on the bill keeps the cost it was sold at, even if that is "not known".
        let mut cost_by_product: HashMap<i64, Option<i64>> =
            products.iter().map(|p| (p.id, Some(p.cost_paise))).collect();
        {
            let mut stmt = tx.prepare(
                "SELECT product_id, cost_paise FROM sale_items WHERE sale_id = ?1 AND product_id IS NOT NULL",
            )?;
            let rows = stmt.query_map(params![req.id], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?)))?;
            for row in rows {
                let (pid, cost) = row?;
                cost_by_product.insert(pid, cost);
            }
        }
        tx.execute("DELETE FROM sale_items WHERE sale_id = ?1", params![req.id])?;

        for line in &quote.lines {
            tx.execute(
                "INSERT INTO sale_items (
                    sale_id, product_id, sku, name, hsn_code, unit, qty, returned_qty,
                    unit_price_paise, line_discount_paise, raw_line_discount_paise,
                    bill_discount_share_paise, gst_rate_bps,
                    taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise, cost_paise
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,0,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
                params![
                    req.id,
                    line.product_id,
                    line.sku,
                    line.name,
                    line.hsn_code,
                    line.unit,
                    line.qty,
                    line.unit_price_paise,
                    line.line_discount_paise + line.bill_discount_share_paise,
                    line.line_discount_paise,
                    line.bill_discount_share_paise,
                    line.gst_rate_bps,
                    line.taxable_paise,
                    line.cgst_paise,
                    line.sgst_paise,
                    line.igst_paise,
                    line.total_paise,
                    cost_by_product.get(&line.product_id)
                ],
            )?;
            tx.execute(
                "UPDATE products SET stock_qty = ROUND(stock_qty - ?1, 3), updated_at = ?2 WHERE id = ?3",
                params![line.qty, now, line.product_id],
            )?;
            tx.execute(
                "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                 VALUES (?1, ?2, 'Bill Edit Apply', ?3, ?4, ?5)",
                params![line.product_id, -line.qty, existing.invoice_no, user.display_name, now],
            )?;
        }

        if let Some(cid) = req.customer_id {
            tx.execute(
                "UPDATE customers SET total_spent_paise = total_spent_paise + ?1 WHERE id = ?2",
                params![total, cid],
            )?;
        }

        // Money already taken keeps its time, so it stays in the shift that took it. Only the
        // difference is recorded now.
        let paid_date = existing.created_at.chars().take(10).collect::<String>();
        let old_rows: Vec<(i64, i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, amount_paise, payment_method FROM sale_payments
                 WHERE sale_id = ?1 AND COALESCE(voided_at, '') = '' ORDER BY id",
            )?;
            let rows = stmt.query_map(params![req.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let mut still_owed: BTreeMap<String, i64> = [("cash", cash_p), ("upi", upi_p), ("card", card_p), ("bank", bank_p)]
            .iter()
            .map(|(m, amt)| (m.to_string(), *amt))
            .collect();
        for (pid, amount, mname) in old_rows {
            let left = still_owed.get(mname.as_str()).copied().unwrap_or(0);
            let keep = amount.min(left);
            if keep > 0 {
                tx.execute(
                    "UPDATE sale_payments SET amount_paise = ?1, customer_id = ?2 WHERE id = ?3",
                    params![keep, req.customer_id, pid],
                )?;
                still_owed.insert(mname, left - keep);
            } else {
                tx.execute("DELETE FROM sale_payments WHERE id = ?1", params![pid])?;
            }
        }
        for (mname, amt) in still_owed {
            if amt > 0 {
                tx.execute(
                    "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, kind, paid_at, notes, created_by, created_at)
                     VALUES (?1, ?2, ?3, ?4, 'payment', ?5, 'Updated bill payment', ?6, ?7)",
                    params![req.id, req.customer_id, amt, mname, paid_date, user.display_name, now],
                )?;
            }
        }

        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "SALE_EDIT",
            "sale",
            &existing.invoice_no,
            &format!(
                "Edited invoice {} total Rs.{} -> Rs.{}, paid Rs.{} -> Rs.{}, items {} -> {}",
                existing.invoice_no,
                rs(existing.grand_total_paise),
                rs(total),
                rs(existing.paid_amount_paise),
                rs(paid_p),
                existing.items.len(),
                quote.lines.len()
            ),
        );

        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_sale_by_id(&conn, req.id)
    }

    fn verify_admin_refund_password(
        &self,
        token: &str,
        password: Option<&str>,
        action_label: &str,
    ) -> PosResult<User> {
        let (admin, pw_hash) = {
            let conn = self.lock();
            let admin = Self::require_admin(&conn, token)?;
            let needed = Self::load_settings(&conn)?.require_refund_password;
            let hash = if needed { Some(Self::password_hash_of(&conn, &admin)?) } else { None };
            (admin, hash)
        };
        if let Some(pw_hash) = pw_hash {
            let pw = password.unwrap_or("");
            if pw.is_empty() {
                return Err(PosError::Forbidden(format!(
                    "Administrator password is required to {}",
                    action_label
                )));
            }
            self.confirm_password(&admin, &pw_hash, pw, "Invalid administrator password")?;
        }
        Ok(admin)
    }

    pub fn refund_sale(
        &self,
        token: &str,
        sale_id: i64,
        reason: &str,
        admin_password: Option<&str>,
    ) -> PosResult<SaleRecord> {
        self.refund_sale_with_method(token, sale_id, reason, admin_password, None)
    }

    pub fn refund_sale_with_method(
        &self,
        token: &str,
        sale_id: i64,
        reason: &str,
        admin_password: Option<&str>,
        refund_method_opt: Option<&str>,
    ) -> PosResult<SaleRecord> {
        let admin = self.verify_admin_refund_password(token, admin_password, "refund a bill")?;
        let mut conn = self.lock();
        let sale = Self::fetch_sale_by_id(&conn, sale_id)?;
        if sale.status == "refunded" {
            return Err(PosError::Conflict("Invoice is already refunded".into()));
        }
        if sale.status == "voided" {
            return Err(PosError::Conflict("Invoice is already voided".into()));
        }
        let today = Self::today_str();
        Self::ensure_day_open(&conn, &today)?;

        let chosen_method = match refund_method_opt.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
            Some(m) => {
                if !matches!(m.as_str(), "cash" | "upi" | "card" | "bank") {
                    return Err(PosError::Validation(
                        "Invalid refund payout method (use cash, upi, card, or bank)".into(),
                    ));
                }
                m
            }
            None => sale.payment_method.clone(),
        };
        let tx = conn.unchecked_transaction()?;
        let credit_note_no = Self::next_credit_note_no(&tx)?;
        let now = Self::now_str();

        // Compute remaining unreturned invoice value & actual refundable cash collected.
        let prev_returned_val: i64 = tx.query_row(
            "SELECT COALESCE(SUM(refund_tax_reversal_paise), 0) FROM sale_returns WHERE sale_id = ?1",
            params![sale_id],
            |r| r.get(0),
        )?;
        let prev_returned_tax: i64 = tx.query_row(
            "SELECT COALESCE(SUM(refund_tax_paise), 0) FROM sale_returns WHERE sale_id = ?1",
            params![sale_id],
            |r| r.get(0),
        )?;
        let remaining_reversal = (sale.grand_total_paise - prev_returned_val).max(0);
        let remaining_tax = (sale.total_tax_paise - prev_returned_tax).max(0);
        // Never refund more cash than was actually collected!
        let cash_refund = (sale.paid_amount_paise - sale.refunded_cash_paise).max(0);

        let new_notes = if reason.trim().is_empty() {
            format!("{} [Refunded {} by {}]", sale.notes, credit_note_no, admin.display_name)
                .trim()
                .to_string()
        } else {
            format!(
                "{} [Refunded {} by {}: {}]",
                sale.notes,
                credit_note_no,
                admin.display_name,
                reason.trim()
            )
            .trim()
            .to_string()
        };
        tx.execute(
            "UPDATE sales SET
                status = 'refunded',
                balance_due_paise = 0,
                payment_status = 'refunded',
                refunded_cash_paise = refunded_cash_paise + ?1,
                notes = ?2,
                credit_note_no = ?3,
                refunded_at = ?4,
                refunded_by = ?5,
                refund_method = ?6
             WHERE id = ?7",
            params![
                cash_refund,
                new_notes,
                credit_note_no,
                now,
                admin.display_name,
                chosen_method,
                sale_id
            ],
        )?;
        tx.execute(
            "INSERT INTO credit_notes (credit_note_no, sale_id, invoice_no, refund_amount_paise, refund_tax_paise, refund_method, reason, refunded_by, refunded_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                credit_note_no,
                sale_id,
                sale.invoice_no,
                remaining_reversal,
                remaining_tax,
                chosen_method,
                reason.trim(),
                admin.display_name,
                now
            ],
        )?;
        tx.execute(
            "INSERT INTO sale_returns (return_no, sale_id, invoice_no, kind, refund_tax_reversal_paise, refund_tax_paise, cash_refund_paise, refund_method, reason, refunded_by, refunded_at)
             VALUES (?1, ?2, ?3, 'full', ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                credit_note_no,
                sale_id,
                sale.invoice_no,
                remaining_reversal,
                remaining_tax,
                cash_refund,
                chosen_method,
                reason.trim(),
                admin.display_name,
                now
            ],
        )?;
        let ret_id = tx.last_insert_rowid();

        if cash_refund > 0 {
            let pay_method_entry = if matches!(chosen_method.as_str(), "cash" | "upi" | "card" | "bank") {
                chosen_method.as_str()
            } else {
                "cash"
            };
            tx.execute(
                "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, kind, paid_at, notes, created_by, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'refund', ?5, ?6, ?7, ?8)",
                params![
                    sale_id,
                    sale.customer_id,
                    cash_refund,
                    pay_method_entry,
                    &now[..10],
                    format!("Refund {}", credit_note_no),
                    admin.display_name,
                    now
                ],
            )?;
        }

        for item in &sale.items {
            let unreturned = ((item.qty - item.returned_qty) * 1000.0).round() / 1000.0;
            if unreturned <= 1e-6 {
                continue;
            }
            tx.execute(
                "UPDATE sale_items SET returned_qty = qty WHERE id = ?1",
                params![item.id],
            )?;
            let (rtaxable, rcgst, rsgst, rigst, rtotal) = if item.returned_qty <= 1e-6 {
                (item.taxable_paise, item.cgst_paise, item.sgst_paise, item.igst_paise, item.total_paise)
            } else {
                let prev_sums: (i64, i64, i64, i64, i64) = tx.query_row(
                    "SELECT COALESCE(SUM(taxable_paise),0), COALESCE(SUM(cgst_paise),0),
                            COALESCE(SUM(sgst_paise),0), COALESCE(SUM(igst_paise),0),
                            COALESCE(SUM(total_paise),0)
                     FROM sale_return_items WHERE sale_item_id = ?1",
                    params![item.id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?;
                (
                    (item.taxable_paise - prev_sums.0).max(0),
                    (item.cgst_paise - prev_sums.1).max(0),
                    (item.sgst_paise - prev_sums.2).max(0),
                    (item.igst_paise - prev_sums.3).max(0),
                    (item.total_paise - prev_sums.4).max(0),
                )
            };
            tx.execute(
                "INSERT INTO sale_return_items (return_id, sale_item_id, product_id, sku, name, qty, taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    ret_id,
                    item.id,
                    item.product_id,
                    item.sku,
                    item.name,
                    unreturned,
                    rtaxable,
                    rcgst,
                    rsgst,
                    rigst,
                    rtotal
                ],
            )?;
            if let Some(pid) = item.product_id {
                tx.execute(
                    "UPDATE products SET stock_qty = ROUND(stock_qty + ?1, 3), updated_at = ?2 WHERE id = ?3",
                    params![unreturned, now, pid],
                )?;
                tx.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Refund Restore', ?3, ?4, ?5)",
                    params![pid, unreturned, credit_note_no, admin.display_name, now],
                )?;
            }
        }
        if let Some(cid) = sale.customer_id {
            tx.execute(
                "UPDATE customers
                 SET total_spent_paise = MAX(0, total_spent_paise - ?1)
                 WHERE id = ?2",
                params![remaining_reversal, cid],
            )?;
        }
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "SALE_REFUND",
            "sale",
            &sale.invoice_no,
            &format!(
                "Refunded {} (credit_note={}, reversal=Rs.{}, cash_refund=Rs.{}, method={}, reason={})",
                sale.invoice_no,
                credit_note_no,
                rs(remaining_reversal),
                rs(cash_refund),
                chosen_method,
                reason.trim()
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_sale_by_id(&conn, sale_id)
    }

    pub fn record_sale_payment(
        &self,
        token: &str,
        req: RecordSalePaymentRequest,
    ) -> PosResult<SaleRecord> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        if req.amount_paise <= 0 {
            return Err(PosError::Validation(
                "Installment payment amount must be greater than zero".into(),
            ));
        }
        let method = req.payment_method.trim().to_ascii_lowercase();
        if !matches!(method.as_str(), "cash" | "upi" | "card" | "bank") {
            return Err(PosError::Validation(
                "Invalid payment method (use cash, upi, card, or bank)".into(),
            ));
        }
        let today = Self::today_str();
        let paid_at = if req.paid_at.trim().is_empty() {
            today.clone()
        } else {
            Self::validate_iso_date(&req.paid_at)?
        };
        if paid_at > today {
            return Err(PosError::Validation(
                "Payment date cannot be in the future".into(),
            ));
        }
        Self::ensure_cashier_collects_today(&user, &paid_at, &today)?;
        let sale = Self::fetch_sale_by_id(&conn, req.sale_id)?;
        let sale_date: String = sale.created_at.chars().take(10).collect();
        if !sale_date.is_empty() && paid_at < sale_date {
            return Err(PosError::Validation(format!(
                "Payment date ({}) cannot be earlier than the invoice date ({})",
                paid_at, sale_date
            )));
        }
        Self::ensure_day_open(&conn, &paid_at)?;
        if sale.status != "completed" {
            return Err(PosError::Conflict(
                "Payments can only be recorded for active (non-refunded/non-voided) bills".into(),
            ));
        }
        if sale.balance_due_paise <= 0 {
            return Err(PosError::Conflict("This bill is already fully paid".into()));
        }
        if req.amount_paise > sale.balance_due_paise {
            return Err(PosError::Validation(format!(
                "Payment (Rs.{}) exceeds remaining balance (Rs.{})",
                rs(req.amount_paise),
                rs(sale.balance_due_paise)
            )));
        }
        let new_paid = sale
            .paid_amount_paise
            .checked_add(req.amount_paise)
            .ok_or_else(|| PosError::Validation("Payment total overflow".into()))?;
        let new_bal = (sale.balance_due_paise - req.amount_paise).max(0);
        let new_status = if new_bal == 0 { "paid" } else { "partial" };
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, kind, paid_at, notes, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, 'payment', ?5, ?6, ?7, ?8)",
            params![
                sale.id,
                sale.customer_id,
                req.amount_paise,
                method,
                paid_at,
                req.notes.trim(),
                user.display_name,
                now
            ],
        )?;
        // Keep original invoice-date tender columns untouched; date-scoped collections live in sale_payments.
        tx.execute(
            "UPDATE sales SET
                paid_amount_paise = ?1,
                balance_due_paise = ?2,
                payment_status = ?3
             WHERE id = ?4",
            params![new_paid, new_bal, new_status, sale.id],
        )?;
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "SALE_PAYMENT",
            "sale",
            &sale.invoice_no,
            &format!(
                "Collected installment Rs.{} via {} for {} (remaining=Rs.{})",
                rs(req.amount_paise),
                method,
                sale.invoice_no,
                rs(new_bal)
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_sale_by_id(&conn, sale.id)
    }

    pub fn list_sale_payments(&self, token: &str, sale_id: i64) -> PosResult<Vec<SalePayment>> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let sale = Self::fetch_sale_by_id(&conn, sale_id)?;
        // Per store rule 1.B: Cashiers may view payments on customer-linked bills to collect dues.
        if !user.role.is_admin_or_above() && sale.customer_id.is_none() {
            Self::ensure_sale_access(&user, &sale, "view")?;
        }
        let mut stmt = conn.prepare(
            "SELECT sp.id, sp.sale_id, ?2, sp.customer_id,
                    sp.amount_paise, sp.payment_method, COALESCE(sp.kind, 'payment'), sp.paid_at, sp.notes,
                    sp.created_by, sp.created_at,
                    COALESCE(sp.voided_at, ''), COALESCE(sp.void_reason, ''), COALESCE(sp.voided_by, '')
             FROM sale_payments sp
             WHERE sp.sale_id = ?1
             ORDER BY sp.paid_at DESC, sp.id DESC",
        )?;
        let rows = stmt.query_map(params![sale_id, sale.invoice_no], |r| {
            Ok(SalePayment {
                id: r.get(0)?,
                sale_id: r.get(1)?,
                invoice_no: r.get(2)?,
                customer_id: r.get(3)?,
                amount_paise: r.get(4)?,
                payment_method: r.get(5)?,
                kind: r.get(6)?,
                paid_at: r.get(7)?,
                notes: r.get(8)?,
                created_by: r.get(9)?,
                created_at: r.get(10)?,
                voided_at: r.get(11)?,
                void_reason: r.get(12)?,
                voided_by: r.get(13)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn repurchase_sale(
        &self,
        token: &str,
        req: RepurchaseSaleRequest,
    ) -> PosResult<SaleRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        let today = Self::today_str();
        Self::ensure_day_open(&conn, &today)?;
        let existing = Self::fetch_sale_by_id(&conn, req.id)?;
        if existing.status != "refunded" {
            return Err(PosError::Conflict(
                "Only refunded invoices can be repurchased".into(),
            ));
        }
        let already: Option<String> = conn
            .query_row(
                "SELECT invoice_no FROM sales WHERE repurchased_from_id = ?1 LIMIT 1",
                params![existing.id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(prev_inv) = already {
            return Err(PosError::Conflict(format!(
                "Invoice '{}' was already repurchased as '{}'",
                existing.invoice_no, prev_inv
            )));
        }
        if existing.items.is_empty() {
            return Err(PosError::Validation(
                "Refunded invoice has no items to repurchase".into(),
            ));
        }

        let mut items: Vec<CartLineInput> = Vec::with_capacity(existing.items.len());
        for it in &existing.items {
            let Some(pid) = it.product_id else {
                return Err(PosError::Validation(format!(
                    "Product '{}' is no longer linked in inventory and cannot be repurchased",
                    it.name
                )));
            };
            let preserved_line_disc = if it.raw_line_discount_paise > 0 || it.bill_discount_share_paise > 0 {
                it.raw_line_discount_paise
            } else if existing.discount_type == DiscountType::None {
                it.line_discount_paise
            } else {
                0
            };
            items.push(CartLineInput {
                product_id: pid,
                qty: it.qty,
                unit_price_paise: Some(it.unit_price_paise),
                line_discount_paise: preserved_line_disc,
            });
        }

        let (quote, products) = Self::build_quote_internal(
            &conn,
            &items,
            &existing.supply_type,
            &existing.discount_type,
            existing.discount_value,
            Some(existing.tax_inclusive),
            existing.no_gst,
            existing.was_rounded(),
        )?;
        Self::ensure_stock_available(&settings, &items, &products, &HashMap::new())?;

        let (cust_name, cust_phone, cust_gstin) = if existing.customer_id.is_some() {
            Self::resolve_customer_snapshot(&conn, existing.customer_id)?
        } else {
            (existing.customer_name.clone(), existing.customer_phone.clone(), existing.customer_gstin.clone())
        };

        let total = quote.grand_total_paise;
        let (method, cash_p, upi_p, card_p, bank_p, tendered_p, change_p, paid_p, bal_p, pay_status) =
            Self::resolve_payment_amounts(
                &req.payment_method,
                total,
                req.cash_paise,
                req.upi_paise,
                req.card_paise,
                req.tendered_paise,
            )?;
        if bal_p > 0 && existing.customer_id.is_none() {
            return Err(PosError::Validation(
                "Repurchased walk-in bill must be paid in full".into(),
            ));
        }

        let tx = conn.unchecked_transaction()?;
        let invoice_no = Self::next_invoice_no(&tx, &settings.invoice_prefix)?;
        let now = Self::now_str();
        let paid_date = &now[..10];
        let notes = if req.notes.trim().is_empty() {
            format!("[Repurchase of {} by {}]", existing.invoice_no, admin.display_name)
        } else {
            format!(
                "{} [Repurchase of {} by {}]",
                req.notes.trim(),
                existing.invoice_no,
                admin.display_name
            )
        };

        tx.execute(
            "INSERT INTO sales (
                invoice_no, customer_id, customer_name, customer_phone, customer_gstin,
                cashier_id, cashier_name, supply_type, tax_inclusive,
                subtotal_paise, discount_paise, taxable_paise,
                cgst_paise, sgst_paise, igst_paise, total_tax_paise,
                round_off_paise, grand_total_paise,
                payment_method, cash_paise, upi_paise, card_paise, bank_paise, tendered_paise, change_paise,
                paid_amount_paise, balance_due_paise, payment_status,
                discount_type, discount_value, notes, status, repurchased_from_id, created_at, no_gst
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12,
                ?13, ?14, ?15, ?16,
                ?17, ?18,
                ?19, ?20, ?21, ?22, ?23, ?24, ?25,
                ?26, ?27, ?28,
                ?29, ?30, ?31, 'completed', ?32, ?33, ?34
            )",
            params![
                invoice_no,
                existing.customer_id,
                cust_name,
                cust_phone,
                cust_gstin,
                admin.id,
                admin.display_name,
                quote.supply_type.as_str(),
                if quote.tax_inclusive { 1 } else { 0 },
                quote.subtotal_paise,
                quote.discount_paise,
                quote.taxable_paise,
                quote.cgst_paise,
                quote.sgst_paise,
                quote.igst_paise,
                quote.total_tax_paise,
                quote.round_off_paise,
                quote.grand_total_paise,
                method,
                cash_p,
                upi_p,
                card_p,
                bank_p,
                tendered_p,
                change_p,
                paid_p,
                bal_p,
                pay_status,
                existing.discount_type.as_str(),
                existing.discount_value,
                notes,
                existing.id,
                now,
                if existing.no_gst { 1 } else { 0 }
            ],
        )?;
        let new_sale_id = tx.last_insert_rowid();

        for (amt, mname) in [
            (cash_p, "cash"),
            (upi_p, "upi"),
            (card_p, "card"),
            (bank_p, "bank"),
        ] {
            if amt > 0 {
                tx.execute(
                    "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, kind, paid_at, notes, created_by, created_at)
                     VALUES (?1, ?2, ?3, ?4, 'payment', ?5, 'Repurchase payment', ?6, ?7)",
                    params![new_sale_id, existing.customer_id, amt, mname, paid_date, admin.display_name, now],
                )?;
            }
        }

        let cost_by_product: HashMap<i64, i64> = products.iter().map(|p| (p.id, p.cost_paise)).collect();
        for line in &quote.lines {
            tx.execute(
                "INSERT INTO sale_items (
                    sale_id, product_id, sku, name, hsn_code, unit, qty, returned_qty,
                    unit_price_paise, line_discount_paise, raw_line_discount_paise,
                    bill_discount_share_paise, gst_rate_bps,
                    taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise, cost_paise
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,0,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
                params![
                    new_sale_id,
                    line.product_id,
                    line.sku,
                    line.name,
                    line.hsn_code,
                    line.unit,
                    line.qty,
                    line.unit_price_paise,
                    line.line_discount_paise + line.bill_discount_share_paise,
                    line.line_discount_paise,
                    line.bill_discount_share_paise,
                    line.gst_rate_bps,
                    line.taxable_paise,
                    line.cgst_paise,
                    line.sgst_paise,
                    line.igst_paise,
                    line.total_paise,
                    cost_by_product.get(&line.product_id)
                ],
            )?;
            tx.execute(
                "UPDATE products SET stock_qty = ROUND(stock_qty - ?1, 3), updated_at = ?2 WHERE id = ?3",
                params![line.qty, now, line.product_id],
            )?;
            tx.execute(
                "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                 VALUES (?1, ?2, 'Repurchase', ?3, ?4, ?5)",
                params![line.product_id, -line.qty, invoice_no, admin.display_name, now],
            )?;
        }

        if let Some(cid) = existing.customer_id {
            tx.execute(
                "UPDATE customers SET total_spent_paise = total_spent_paise + ?1 WHERE id = ?2",
                params![total, cid],
            )?;
        }

        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "SALE_REPURCHASE",
            "sale",
            &invoice_no,
            &format!("Repurchased {} as {}", existing.invoice_no, invoice_no),
        );

        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_sale_by_id(&conn, new_sale_id)
    }

    pub fn export_sales_csv(
        &self,
        token: &str,
        from_date: Option<&str>,
        to_date: Option<&str>,
    ) -> PosResult<String> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let (from_ok, to_ok) = Self::validate_date_range(from_date, to_date)?;

        let mut sql = String::from(
            "SELECT invoice_no, created_at, customer_name, customer_gstin, cashier_name,
                    status, credit_note_no, refunded_at, payment_method,
                    taxable_paise, cgst_paise, sgst_paise, igst_paise, total_tax_paise,
                    discount_paise, round_off_paise, grand_total_paise
             FROM sales WHERE 1=1",
        );
        let mut args: Vec<String> = Vec::new();
        if user.role == UserRole::Cashier {
            let cutoff = (Local::now().naive_local() - chrono::Duration::seconds(3600))
                .format("%Y-%m-%d %H:%M:%S")
                .to_string();
            sql.push_str(" AND cashier_id = ? AND created_at >= ?");
            args.push(user.id.to_string());
            args.push(cutoff);
        }
        if let Some(f) = from_ok {
            sql.push_str(" AND created_at >= ?");
            args.push(format!("{} 00:00:00", f));
        }
        if let Some(t) = to_ok {
            let to_next = chrono::NaiveDate::parse_from_str(&t, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.succ_opt())
                .map(|d| format!("{} 00:00:00", d.format("%Y-%m-%d")))
                .unwrap_or_else(|| format!("{} 23:59:59", t));
            sql.push_str(" AND created_at < ?");
            args.push(to_next);
        }
        sql.push_str(" ORDER BY id DESC LIMIT 50000");

        let mut wtr = csv::Writer::from_writer(Vec::new());
        wtr.write_record([
            "invoice_no",
            "date_time",
            "customer_name",
            "customer_gstin",
            "cashier",
            "status",
            "credit_note_no",
            "refunded_at",
            "payment_method",
            "taxable_inr",
            "cgst_inr",
            "sgst_inr",
            "igst_inr",
            "total_tax_inr",
            "discount_inr",
            "round_off_inr",
            "grand_total_inr",
        ])?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Option<String>>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, i64>(10)?,
                r.get::<_, i64>(11)?,
                r.get::<_, i64>(12)?,
                r.get::<_, i64>(13)?,
                r.get::<_, i64>(14)?,
                r.get::<_, i64>(15)?,
                r.get::<_, i64>(16)?,
            ))
        })?;
        for row in rows {
            let (inv, dt, cname, cgst_in, cashier, status, cn, ref_at, pm, taxab, cgst, sgst, igst, ttax, disc, roff, gtot) = row?;
            wtr.write_record([
                Self::csv_safe(inv),
                dt,
                Self::csv_safe(cname),
                Self::csv_safe(cgst_in),
                Self::csv_safe(cashier),
                status,
                cn.unwrap_or_default(),
                ref_at.unwrap_or_default(),
                pm,
                format!("{:.2}", taxab as f64 / 100.0),
                format!("{:.2}", cgst as f64 / 100.0),
                format!("{:.2}", sgst as f64 / 100.0),
                format!("{:.2}", igst as f64 / 100.0),
                format!("{:.2}", ttax as f64 / 100.0),
                format!("{:.2}", disc as f64 / 100.0),
                format!("{:.2}", roff as f64 / 100.0),
                format!("{:.2}", gtot as f64 / 100.0),
            ])?;
        }
        let bytes = wtr.into_inner().map_err(|e| PosError::Validation(e.to_string()))?;
        String::from_utf8(bytes).map_err(|e| PosError::Validation(e.to_string()))
    }

    // -------------------------------------------------------------------------
    // Hold / Park Bills
    // -------------------------------------------------------------------------

    pub fn hold_bill(&self, token: &str, req: HoldBillRequest) -> PosResult<HeldBill> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        if req.items.is_empty() {
            return Err(PosError::Validation("Cannot hold an empty cart".into()));
        }
        let tax_inc = req.tax_inclusive.unwrap_or(settings.tax_inclusive);
        let (quote, products) = Self::build_quote_internal(
            &conn,
            &req.items,
            &req.supply_type,
            &req.discount_type,
            req.discount_value,
            Some(tax_inc),
            req.no_gst,
            req.round_off,
        )?;
        Self::ensure_price_override_allowed(&user, &req.items, &products)?;
        if !settings.allow_negative_stock {
            let mut need_by_prod: std::collections::HashMap<i64, f64> =
                std::collections::HashMap::new();
            for it in &req.items {
                *need_by_prod.entry(it.product_id).or_insert(0.0) += it.qty;
            }
            for (pid, need) in need_by_prod {
                if let Some(p) = products.iter().find(|p| p.id == pid) {
                    if need > p.stock_qty + 1e-6 {
                        return Err(PosError::Validation(format!(
                            "Insufficient stock to hold '{}': available {}, requested {}",
                            p.name, p.stock_qty, need
                        )));
                    }
                }
            }
        }
        let (cust_name, _, _) = Self::resolve_customer_snapshot(&conn, req.customer_id)?;
        let stored_discount_value = match req.discount_type {
            DiscountType::None => 0.0,
            DiscountType::Flat => quote.bill_discount_paise as f64 / 100.0,
            DiscountType::Percent => req.discount_value,
        };
        let cart_json = serde_json::to_string(&req.items)?;
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        let prev_seq: i64 = tx
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM settings WHERE key = 'hold_seq'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let max_id: i64 =
            tx.query_row("SELECT COALESCE(MAX(id), 0) FROM held_bills", [], |r| r.get(0))?;
        let next_seq = prev_seq.max(max_id) + 1;
        let hold_code = format!("HOLD-{:03}", next_seq);
        let label = if req.label.trim().is_empty() {
            format!("Parked Bill #{}", next_seq)
        } else {
            req.label.trim().to_string()
        };
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('hold_seq', ?1)",
            params![next_seq.to_string()],
        )?;
        tx.execute(
            "INSERT INTO held_bills (hold_code, label, customer_id, cart_json, discount_type, discount_value, supply_type, tax_inclusive, no_gst, notes, cashier_id, cashier_name, created_at, round_off)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?13, ?9, ?10, ?11, ?12, ?14)",
            params![
                hold_code,
                label,
                req.customer_id,
                cart_json,
                req.discount_type.as_str(),
                stored_discount_value,
                req.supply_type.as_str(),
                if tax_inc { 1 } else { 0 },
                req.notes.trim(),
                user.id,
                user.display_name,
                now,
                if req.no_gst { 1 } else { 0 },
                req.round_off,
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(HeldBill {
            id,
            hold_code,
            label,
            customer_id: req.customer_id,
            customer_name: cust_name,
            item_count: req.items.len(),
            items: req.items,
            discount_type: req.discount_type,
            discount_value: stored_discount_value,
            supply_type: req.supply_type,
            tax_inclusive: tax_inc,
            no_gst: req.no_gst,
            round_off: req.round_off,
            has_unavailable_items: false,
            notes: req.notes,
            cashier_name: user.display_name,
            estimated_total_paise: quote.grand_total_paise,
            created_at: now,
        })
    }

    pub fn list_held_bills(&self, token: &str) -> PosResult<Vec<HeldBill>> {
        let conn = self.lock();
        let _user = Self::require_user(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT h.id, h.hold_code, h.label, h.customer_id, COALESCE(c.name, 'Walk-in Customer'),
                    h.cart_json, h.discount_type, h.discount_value, h.supply_type,
                    COALESCE(h.tax_inclusive, 1), h.notes,
                    h.cashier_name, h.created_at, COALESCE(h.no_gst, 0), h.round_off
             FROM held_bills h
             LEFT JOIN customers c ON c.id = h.customer_id
             ORDER BY h.id DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, f64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, i64>(9)? != 0,
                    r.get::<_, String>(10)?,
                    r.get::<_, String>(11)?,
                    r.get::<_, String>(12)?,
                    r.get::<_, i64>(13)? != 0,
                    r.get::<_, Option<bool>>(14)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut out = Vec::with_capacity(rows.len());
        for (id, code, label, cid, cname, json, dt, dv, st, tax_inc, notes, cashier, created, no_gst, round_off) in rows {
            let (items, corrupt_json): (Vec<CartLineInput>, bool) = match serde_json::from_str(&json) {
                Ok(parsed) => (parsed, false),
                Err(e) => {
                    eprintln!("Corrupt held bill {} ({}) cart_json: {}", id, code, e);
                    (Vec::new(), true)
                }
            };
            let discount_type = DiscountType::from_db(&dt);
            let supply_type = SupplyType::from_db(&st);
            let (est, unavail) = if corrupt_json {
                (0, true)
            } else {
                match Self::build_quote_internal(
                    &conn,
                    &items,
                    &supply_type,
                    &discount_type,
                    dv,
                    Some(tax_inc),
                    no_gst,
                    round_off,
                ) {
                    Ok((q, _)) => (q.grand_total_paise, false),
                    Err(_) => (0, true),
                }
            };
            out.push(HeldBill {
                id,
                hold_code: code,
                label,
                customer_id: cid,
                customer_name: cname,
                item_count: items.len(),
                items,
                discount_type,
                discount_value: dv,
                supply_type,
                tax_inclusive: tax_inc,
                no_gst,
                round_off,
                has_unavailable_items: unavail,
                notes,
                cashier_name: cashier,
                estimated_total_paise: est,
                created_at: created,
            });
        }
        Ok(out)
    }

    pub fn delete_held_bill(&self, token: &str, hold_id: i64) -> PosResult<()> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        let (code, label, items_json): (String, String, String) = tx
            .query_row(
                "SELECT hold_code, label, cart_json FROM held_bills WHERE id = ?1",
                params![hold_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Held bill not found".into()))?;
        tx.execute("DELETE FROM held_bills WHERE id = ?1", params![hold_id])?;
        let items: Vec<CartLineInput> = serde_json::from_str(&items_json).unwrap_or_default();
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "HELD_BILL_DELETE",
            "held_bill",
            &code,
            &format!("Discarded held bill {} '{}' with {} item(s)", code, label, items.len()),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Shop Expenses Tracker (Admin Only)
    // -------------------------------------------------------------------------

    fn row_to_expense(r: &rusqlite::Row<'_>) -> rusqlite::Result<ExpenseRecord> {
        Ok(ExpenseRecord {
            id: r.get(0)?,
            expense_date: r.get(1)?,
            category: r.get(2)?,
            description: r.get(3)?,
            amount_paise: r.get(4)?,
            paid_amount_paise: r.get(5)?,
            balance_due_paise: r.get(6)?,
            due_date: r.get(7)?,
            status: r.get(8)?,
            payment_method: r.get(9)?,
            vendor: r.get(10)?,
            notes: r.get(11)?,
            created_by: r.get(12)?,
            created_at: r.get(13)?,
        })
    }

    pub fn list_expenses(
        &self,
        token: &str,
        search: Option<&str>,
        category: Option<&str>,
        from_date: Option<&str>,
        to_date: Option<&str>,
        limit: i64,
    ) -> PosResult<Vec<ExpenseRecord>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let (from_ok, to_ok) = Self::validate_date_range(from_date, to_date)?;

        let mut sql = String::from(
            "SELECT id, expense_date, category, description, amount_paise,
                    COALESCE(paid_amount_paise, amount_paise),
                    COALESCE(balance_due_paise, 0),
                    COALESCE(due_date, ''),
                    COALESCE(status, 'paid'),
                    payment_method, vendor, notes, created_by, created_at
             FROM expenses WHERE 1=1",
        );
        let mut args: Vec<String> = Vec::new();
        if let Some(f) = from_ok {
            sql.push_str(" AND expense_date >= ?");
            args.push(f);
        }
        if let Some(t) = to_ok {
            sql.push_str(" AND expense_date <= ?");
            args.push(t);
        }
        if let Some(cat) = category.filter(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("all")) {
            sql.push_str(" AND category = ? COLLATE NOCASE");
            args.push(cat.trim().to_string());
        }
        if let Some(q) = search.filter(|s| !s.trim().is_empty()) {
            let pat = format!("%{}%", Self::escape_like(q.trim()));
            sql.push_str(" AND (description LIKE ? ESCAPE '\\' OR vendor LIKE ? ESCAPE '\\' OR category LIKE ? ESCAPE '\\' OR notes LIKE ? ESCAPE '\\')");
            for _ in 0..4 {
                args.push(pat.clone());
            }
        }
        sql.push_str(&format!(
            " ORDER BY expense_date DESC, id DESC LIMIT {}",
            limit.clamp(1, 50_000)
        ));

        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), Self::row_to_expense)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn upsert_expense(
        &self,
        token: &str,
        req: UpsertExpenseRequest,
    ) -> PosResult<ExpenseRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;

        let description = req.description.trim().to_string();
        if description.is_empty() {
            return Err(PosError::Validation(
                "Expense description is required".into(),
            ));
        }
        Self::check_amount(req.amount_paise, "Expense amount")?;
        if req.amount_paise <= 0 {
            return Err(PosError::Validation(
                "Expense amount must be greater than zero".into(),
            ));
        }
        let today = Self::today_str();
        let expense_date = if req.expense_date.trim().is_empty() {
            today.clone()
        } else {
            Self::validate_iso_date(&req.expense_date)?
        };
        if expense_date > today {
            return Err(PosError::Validation(
                "Expense date cannot be in the future".into(),
            ));
        }
        Self::ensure_day_open(&conn, &expense_date)?;
        let due_date = if req.due_date.trim().is_empty() {
            String::new()
        } else {
            Self::validate_iso_date(&req.due_date)?
        };
        let category = if req.category.trim().is_empty() {
            "General".to_string()
        } else {
            req.category.trim().to_string()
        };
        let method = req.payment_method.trim().to_ascii_lowercase();
        if !matches!(method.as_str(), "cash" | "upi" | "card" | "bank") {
            return Err(PosError::Validation(
                "Invalid payment method (use cash, upi, card, or bank)".into(),
            ));
        }
        let now = Self::now_str();
        let is_edit = req.id.is_some();

        let tx = conn.unchecked_transaction()?;
        let id = if let Some(eid) = req.id {
            let cur_paid: i64 = tx
                .query_row(
                    "SELECT COALESCE(paid_amount_paise, amount_paise) FROM expenses WHERE id = ?1",
                    params![eid],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| PosError::NotFound("Expense record not found".into()))?;
            if req.amount_paise < cur_paid {
                return Err(PosError::Validation(format!(
                    "Total bill amount (Rs.{}) cannot be less than already paid installments (Rs.{})",
                    rs(req.amount_paise),
                    rs(cur_paid)
                )));
            }
            let bal = (req.amount_paise - cur_paid).max(0);
            let status = if bal == 0 {
                "paid"
            } else if cur_paid > 0 {
                "partial"
            } else {
                "unpaid"
            };
            tx.execute(
                "UPDATE expenses
                 SET expense_date = ?1, category = ?2, description = ?3,
                     amount_paise = ?4, balance_due_paise = ?5, due_date = ?6,
                     status = ?7, payment_method = ?8, vendor = ?9, notes = ?10
                 WHERE id = ?11",
                params![
                    expense_date,
                    category,
                    description,
                    req.amount_paise,
                    bal,
                    due_date,
                    status,
                    method,
                    req.vendor.trim(),
                    req.notes.trim(),
                    eid
                ],
            )?;
            eid
        } else {
            let initial_paid = req.initial_paid_paise.unwrap_or(req.amount_paise);
            if initial_paid < 0 || initial_paid > req.amount_paise {
                return Err(PosError::Validation(
                    "Initial paid amount must be between 0 and total bill amount".into(),
                ));
            }
            let bal = req.amount_paise - initial_paid;
            let status = if bal == 0 {
                "paid"
            } else if initial_paid > 0 {
                "partial"
            } else {
                "unpaid"
            };
            tx.execute(
                "INSERT INTO expenses (
                    expense_date, category, description, amount_paise,
                    paid_amount_paise, balance_due_paise, due_date, status,
                    payment_method, vendor, notes, created_by, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    expense_date,
                    category,
                    description,
                    req.amount_paise,
                    initial_paid,
                    bal,
                    due_date,
                    status,
                    method,
                    req.vendor.trim(),
                    req.notes.trim(),
                    admin.display_name,
                    now
                ],
            )?;
            let new_id = tx.last_insert_rowid();
            if initial_paid > 0 {
                tx.execute(
                    "INSERT INTO expense_payments (expense_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        new_id,
                        initial_paid,
                        method,
                        expense_date,
                        if bal == 0 { "Full payment" } else { "Initial installment" },
                        admin.display_name,
                        now
                    ],
                )?;
            }
            new_id
        };

        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            if is_edit { "EXPENSE_UPDATE" } else { "EXPENSE_CREATE" },
            "expense",
            &id.to_string(),
            &format!(
                "{} expense '{}' Rs.{} ({})",
                if is_edit { "Updated" } else { "Added" },
                description,
                rs(req.amount_paise),
                category
            ),
        );

        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT id, expense_date, category, description, amount_paise,
                    COALESCE(paid_amount_paise, amount_paise),
                    COALESCE(balance_due_paise, 0),
                    COALESCE(due_date, ''),
                    COALESCE(status, 'paid'),
                    payment_method, vendor, notes, created_by, created_at
             FROM expenses WHERE id = ?1",
            params![id],
            Self::row_to_expense,
        )
        .map_err(Into::into)
    }

    pub fn record_expense_payment(
        &self,
        token: &str,
        req: RecordExpensePaymentRequest,
    ) -> PosResult<ExpenseRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        if req.amount_paise <= 0 {
            return Err(PosError::Validation(
                "Installment payment amount must be greater than zero".into(),
            ));
        }
        let method = req.payment_method.trim().to_ascii_lowercase();
        if !matches!(method.as_str(), "cash" | "upi" | "card" | "bank") {
            return Err(PosError::Validation(
                "Invalid payment method (use cash, upi, card, or bank)".into(),
            ));
        }
        let today = Self::today_str();
        let paid_at = if req.paid_at.trim().is_empty() {
            today.clone()
        } else {
            Self::validate_iso_date(&req.paid_at)?
        };
        if paid_at > today {
            return Err(PosError::Validation(
                "Payment date cannot be in the future".into(),
            ));
        }
        let exp: ExpenseRecord = conn
            .query_row(
                "SELECT id, expense_date, category, description, amount_paise,
                        COALESCE(paid_amount_paise, amount_paise),
                        COALESCE(balance_due_paise, 0),
                        COALESCE(due_date, ''),
                        COALESCE(status, 'paid'),
                        payment_method, vendor, notes, created_by, created_at
                 FROM expenses WHERE id = ?1",
                params![req.expense_id],
                Self::row_to_expense,
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Expense record not found".into()))?;
        if !exp.expense_date.is_empty() && paid_at < exp.expense_date {
            return Err(PosError::Validation(format!(
                "Payment date ({}) cannot be earlier than the expense date ({})",
                paid_at, exp.expense_date
            )));
        }
        Self::ensure_day_open(&conn, &paid_at)?;
        if exp.balance_due_paise <= 0 {
            return Err(PosError::Conflict("This expense bill is already fully paid".into()));
        }
        if req.amount_paise > exp.balance_due_paise {
            return Err(PosError::Validation(format!(
                "Payment (Rs.{}) exceeds remaining balance (Rs.{})",
                rs(req.amount_paise),
                rs(exp.balance_due_paise)
            )));
        }
        let new_paid = exp
            .paid_amount_paise
            .checked_add(req.amount_paise)
            .ok_or_else(|| PosError::Validation("Expense payment overflow".into()))?;
        let new_bal = (exp.amount_paise - new_paid).max(0);
        let new_status = if new_bal == 0 { "paid" } else { "partial" };
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO expense_payments (expense_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                exp.id,
                req.amount_paise,
                method,
                paid_at,
                req.notes.trim(),
                admin.display_name,
                now
            ],
        )?;
        tx.execute(
            "UPDATE expenses SET paid_amount_paise = ?1, balance_due_paise = ?2, status = ?3 WHERE id = ?4",
            params![new_paid, new_bal, new_status, exp.id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "EXPENSE_PAYMENT",
            "expense",
            &exp.id.to_string(),
            &format!(
                "Paid installment Rs.{} via {} for '{}' (remaining=Rs.{})",
                rs(req.amount_paise),
                method,
                exp.description,
                rs(new_bal)
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT id, expense_date, category, description, amount_paise,
                    COALESCE(paid_amount_paise, amount_paise),
                    COALESCE(balance_due_paise, 0),
                    COALESCE(due_date, ''),
                    COALESCE(status, 'paid'),
                    payment_method, vendor, notes, created_by, created_at
             FROM expenses WHERE id = ?1",
            params![exp.id],
            Self::row_to_expense,
        )
        .map_err(Into::into)
    }

    pub fn list_expense_payments(
        &self,
        token: &str,
        expense_id: i64,
    ) -> PosResult<Vec<ExpensePayment>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT id, expense_id, amount_paise, payment_method, paid_at, notes, created_by, created_at,
                    COALESCE(voided_at, ''), COALESCE(void_reason, ''), COALESCE(voided_by, '')
             FROM expense_payments WHERE expense_id = ?1
             ORDER BY paid_at DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![expense_id], |r| {
            Ok(ExpensePayment {
                id: r.get(0)?,
                expense_id: r.get(1)?,
                amount_paise: r.get(2)?,
                payment_method: r.get(3)?,
                paid_at: r.get(4)?,
                notes: r.get(5)?,
                created_by: r.get(6)?,
                created_at: r.get(7)?,
                voided_at: r.get(8)?,
                void_reason: r.get(9)?,
                voided_by: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn delete_expense(&self, token: &str, expense_id: i64) -> PosResult<()> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let (desc, exp_date): (String, String) = conn
            .query_row(
                "SELECT description, expense_date FROM expenses WHERE id = ?1",
                params![expense_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Expense record not found".into()))?;
        Self::ensure_day_open(&conn, &exp_date)?;
        let pay_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM expense_payments WHERE expense_id = ?1 AND COALESCE(voided_at, '') = ''",
            params![expense_id],
            |r| r.get(0),
        )?;
        if pay_count > 0 {
            return Err(PosError::Conflict(format!(
                "Cannot delete expense with {} recorded payment(s). Void/reverse the payments first to preserve cash-flow history.",
                pay_count
            )));
        }
        let tx = conn.unchecked_transaction()?;
        let affected = tx.execute("DELETE FROM expenses WHERE id = ?1", params![expense_id])?;
        if affected == 0 {
            return Err(PosError::NotFound("Expense record not found".into()));
        }
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "EXPENSE_DELETE",
            "expense",
            &expense_id.to_string(),
            &format!("Deleted expense '{}'", desc),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    pub fn export_expenses_csv(
        &self,
        token: &str,
        from_date: Option<&str>,
        to_date: Option<&str>,
    ) -> PosResult<String> {
        let rows = self.list_expenses(token, None, None, from_date, to_date, 50_000)?;
        let mut wtr = csv::Writer::from_writer(Vec::new());
        wtr.write_record([
            "date",
            "category",
            "description",
            "vendor",
            "payment_method",
            "amount_inr",
            "paid_inr",
            "balance_due_inr",
            "status",
            "due_date",
            "notes",
            "created_by",
        ])?;
        for e in rows {
            wtr.write_record([
                e.expense_date,
                Self::csv_safe(e.category),
                Self::csv_safe(e.description),
                Self::csv_safe(e.vendor),
                e.payment_method,
                format!("{:.2}", e.amount_paise as f64 / 100.0),
                format!("{:.2}", e.paid_amount_paise as f64 / 100.0),
                format!("{:.2}", e.balance_due_paise as f64 / 100.0),
                e.status,
                e.due_date,
                Self::csv_safe(e.notes),
                Self::csv_safe(e.created_by),
            ])?;
        }
        let bytes = wtr.into_inner().map_err(|e| PosError::Validation(e.to_string()))?;
        String::from_utf8(bytes).map_err(|e| PosError::Validation(e.to_string()))
    }

    // -------------------------------------------------------------------------
    // Dashboard & Reports
    // -------------------------------------------------------------------------

    pub fn get_dashboard_snapshot(&self, token: &str) -> PosResult<DashboardSnapshot> {
        let conn = self.lock();
        let _user = Self::require_user(&conn, token)?;
        let today = Self::today_str();
        let day_end = format!("{}~", today);
        let (today_gross, today_bills): (i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(grand_total_paise),0), COALESCE(SUM(status = 'completed'),0)
             FROM sales WHERE status IN ('completed', 'refunded') AND created_at BETWEEN ?1 AND ?2",
            params![today, day_end],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // The same net figure as the day-end report.
        let today_sales_paise = today_gross - Self::returned_value(&conn, &today, &day_end)?;
        let today_tax_paise: i64 = conn.query_row(
            &format!(
                "SELECT COALESCE(SUM(sign * (cgst_paise + sgst_paise + igst_paise)), 0) FROM {} WHERE at >= ?1 AND at < ?2",
                Self::SOLD_AND_RETURNED
            ),
            params![today, day_end],
            |r| r.get(0),
        )?;
        let low_stock_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM products WHERE active = 1 AND stock_qty <= low_stock_threshold",
            [],
            |r| r.get(0),
        )?;
        let held_bill_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM held_bills", [], |r| r.get(0))?;
        let product_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM products WHERE active = 1",
            [],
            |r| r.get(0),
        )?;
        let customer_count: i64 =
            conn.query_row("SELECT COUNT(*) FROM customers", [], |r| r.get(0))?;
        Ok(DashboardSnapshot {
            today_sales_paise,
            today_bills,
            today_tax_paise,
            low_stock_count,
            held_bill_count,
            product_count,
            customer_count,
        })
    }

    pub fn get_sales_report(
        &self,
        token: &str,
        from_date: Option<&str>,
        to_date: Option<&str>,
    ) -> PosResult<SalesReport> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let today = Self::today_str();
        let from = match from_date.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(s) => Self::validate_iso_date(s)?,
            None => today.clone(),
        };
        let to = match to_date.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(s) => Self::validate_iso_date(s)?,
            None => today.clone(),
        };
        if from > to {
            return Err(PosError::Validation(
                "Report 'From' date cannot be after 'To' date".into(),
            ));
        }

        let to_next = chrono::NaiveDate::parse_from_str(&to, "%Y-%m-%d")
            .ok()
            .and_then(|d| d.succ_opt())
            .map(|d| format!("{} 00:00:00", d.format("%Y-%m-%d")))
            .unwrap_or_else(|| format!("{} 23:59:59", to));
        let from_ts = format!("{} 00:00:00", from);

        // Bills are stored in id order. When the period fills most of an id range, reading that range in
        // order is much quicker than jumping to each bill from the date index. Backdated bills can make
        // the range sparse; then the date index is used.
        let (first_id, last_id, in_range): (i64, i64, i64) = conn.query_row(
            "SELECT COALESCE(MIN(id),0), COALESCE(MAX(id),0), COUNT(*) FROM sales WHERE created_at >= ?1 AND created_at < ?2",
            params![from_ts, to_next],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let in_period = if (last_id - first_id) / 2 < in_range {
            "s.id BETWEEN ?3 AND ?4 AND +s.created_at >= ?1 AND +s.created_at < ?2"
        } else {
            "s.created_at >= ?1 AND s.created_at < ?2 AND ?3 <= ?4"
        };

        let (bill_count, gross_sales_paise, discount_paise, round_off_paise): (i64, i64, i64, i64) = conn.query_row(
            &format!("SELECT COUNT(*),
                    COALESCE(SUM(grand_total_paise),0),
                    COALESCE(SUM(discount_paise),0),
                    COALESCE(SUM(round_off_paise),0)
             FROM sales s
             WHERE s.status IN ('completed', 'refunded') AND {}", in_period),
            params![from_ts, to_next, first_id, last_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        // Cash-basis collections attributed by actual payment date (sale_payments.paid_at),
        // netting out refunds paid out, plus fallback for legacy pre-v3 rows with no sale_payments rows.
        let (pay_cash, pay_upi, pay_card, pay_bank): (i64, i64, i64, i64) = conn.query_row(
            "SELECT
                COALESCE(SUM(CASE WHEN payment_method = 'cash' THEN (CASE WHEN COALESCE(kind,'payment') = 'refund' THEN -amount_paise ELSE amount_paise END) ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN payment_method = 'upi'  THEN (CASE WHEN COALESCE(kind,'payment') = 'refund' THEN -amount_paise ELSE amount_paise END) ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN payment_method = 'card' THEN (CASE WHEN COALESCE(kind,'payment') = 'refund' THEN -amount_paise ELSE amount_paise END) ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN payment_method = 'bank' THEN (CASE WHEN COALESCE(kind,'payment') = 'refund' THEN -amount_paise ELSE amount_paise END) ELSE 0 END), 0)
             FROM (SELECT payment_method, kind, amount_paise, paid_at, voided_at, created_at FROM sale_payments
                   UNION ALL
                   SELECT payment_method, 'payment', amount_paise, paid_at, voided_at, created_at FROM customer_payments)
             WHERE paid_at BETWEEN ?1 AND ?2 || '~'
               AND COALESCE(voided_at, '') = ''",
            params![from, to],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let (leg_cash, leg_upi, leg_card, leg_bank): (i64, i64, i64, i64) = conn.query_row(
            &format!("SELECT COALESCE(SUM(s.cash_paise),0), COALESCE(SUM(s.upi_paise),0),
                    COALESCE(SUM(s.card_paise),0), COALESCE(SUM(COALESCE(s.bank_paise,0)),0)
             FROM sales s
             WHERE s.status = 'completed' AND {}
               AND NOT EXISTS (SELECT 1 FROM sale_payments sp WHERE sp.sale_id = s.id AND COALESCE(sp.voided_at, '') = '')", in_period),
            params![from_ts, to_next, first_id, last_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        let cash_paise = pay_cash + leg_cash;
        let upi_paise = pay_upi + leg_upi;
        let card_paise = pay_card + leg_card;
        let bank_paise = pay_bank + leg_bank;

        let void_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sales
             WHERE status = 'voided'
               AND COALESCE(voided_at, created_at) >= ?1 AND COALESCE(voided_at, created_at) < ?2",
            params![from_ts, to_next],
            |r| r.get(0),
        )?;

        // Attribute full/partial refunds to return/credit-note date (CGST s.34).
        let (refund_count, refund_total_paise): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(grand_total_paise),0)
             FROM sales
             WHERE status = 'refunded'
               AND COALESCE(refunded_at, created_at) >= ?1 AND COALESCE(refunded_at, created_at) < ?2",
            params![from_ts, to_next],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let returns_total_paise = Self::returned_value(&conn, &from_ts, &to_next)?;
        let cash_refunds_paise: i64 = conn.query_row(
            "SELECT COALESCE(SUM(cash_refund_paise), 0) FROM sale_returns WHERE refunded_at >= ?1 AND refunded_at < ?2",
            params![from_ts, to_next],
            |r| r.get(0),
        )?;

        // The figures of `SOLD_AND_RETURNED`, all from one pass over the items.
        let mut slabs: BTreeMap<i32, GstSlabReportRow> = BTreeMap::new();
        let mut hsns: HashMap<String, Vec<HsnSummaryRow>> = HashMap::new();
        let mut tops: HashMap<String, TopProductRow> = HashMap::new();
        let mut day_tax: BTreeMap<String, i64> = BTreeMap::new();
        let sold = format!(
            "SELECT si.gst_rate_bps, si.taxable_paise, si.cgst_paise, si.sgst_paise, si.igst_paise,
                    si.hsn_code, si.qty, si.sku, si.name, si.total_paise, s.created_at
             FROM sales s CROSS JOIN sale_items si ON si.sale_id = s.id
             WHERE s.status IN ('completed', 'refunded') AND {}",
            in_period
        );
        let returned = format!(
            "SELECT gst_rate_bps, -taxable_paise, -cgst_paise, -sgst_paise, -igst_paise, hsn_code, -qty, sku, name, -total_paise, at
             FROM {} WHERE sign < 0 AND at >= ?1 AND at < ?2 AND ?3 <= ?4",
            Self::SOLD_AND_RETURNED
        );
        for sql in [sold, returned] {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query(params![from_ts, to_next, first_id, last_id])?;
            while let Some(r) = rows.next()? {
                let rate: i32 = r.get(0)?;
                let (taxable, cgst, sgst, igst): (i64, i64, i64, i64) = (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
                let tax = cgst.saturating_add(sgst).saturating_add(igst);
                let text = |i: usize| r.get_ref(i).map(|v| v.as_str().unwrap_or(""));
                let qty: f64 = r.get(6)?;

                let day = text(10)?;
                let day = day.get(..10).unwrap_or(day);
                match day_tax.get_mut(day) {
                    Some(t) => *t = t.saturating_add(tax),
                    None => {
                        day_tax.insert(day.to_string(), tax);
                    }
                }

                let slab = slabs.entry(rate).or_insert_with(|| GstSlabReportRow {
                    gst_rate_bps: rate,
                    taxable_paise: 0,
                    cgst_paise: 0,
                    sgst_paise: 0,
                    igst_paise: 0,
                    total_tax_paise: 0,
                });
                slab.taxable_paise = slab.taxable_paise.saturating_add(taxable);
                slab.cgst_paise = slab.cgst_paise.saturating_add(cgst);
                slab.sgst_paise = slab.sgst_paise.saturating_add(sgst);
                slab.igst_paise = slab.igst_paise.saturating_add(igst);
                slab.total_tax_paise = slab.total_tax_paise.saturating_add(tax);

                let code = match text(5)?.trim_matches(' ') {
                    "" => "N/A",
                    c => c,
                };
                if !hsns.contains_key(code) {
                    hsns.insert(code.to_string(), Vec::new());
                }
                if let Some(rates) = hsns.get_mut(code) {
                    let at = rates.iter().position(|h| h.gst_rate_bps == rate).unwrap_or_else(|| {
                        rates.push(HsnSummaryRow {
                            hsn_code: code.to_string(),
                            gst_rate_bps: rate,
                            total_qty: 0.0,
                            taxable_paise: 0,
                            cgst_paise: 0,
                            sgst_paise: 0,
                            igst_paise: 0,
                            total_tax_paise: 0,
                        });
                        rates.len() - 1
                    });
                    let h = &mut rates[at];
                    h.total_qty += qty;
                    h.taxable_paise = h.taxable_paise.saturating_add(taxable);
                    h.cgst_paise = h.cgst_paise.saturating_add(cgst);
                    h.sgst_paise = h.sgst_paise.saturating_add(sgst);
                    h.igst_paise = h.igst_paise.saturating_add(igst);
                    h.total_tax_paise = h.total_tax_paise.saturating_add(tax);
                }

                let (sku, name) = (text(7)?, text(8)?);
                if !tops.contains_key(sku) {
                    let row = TopProductRow { sku: sku.to_string(), name: String::new(), qty_sold: 0.0, revenue_paise: 0 };
                    tops.insert(sku.to_string(), row);
                }
                if let Some(t) = tops.get_mut(sku) {
                    if name > t.name.as_str() {
                        t.name = name.to_string();
                    }
                    t.qty_sold += qty;
                    t.revenue_paise = t.revenue_paise.saturating_add(r.get(9)?);
                }
            }
        }
        // GST figures are what is owed for the period: sales less credit notes.
        let (mut taxable_paise, mut cgst_paise, mut sgst_paise, mut igst_paise) = (0i64, 0i64, 0i64, 0i64);
        for g in slabs.values() {
            taxable_paise = taxable_paise.saturating_add(g.taxable_paise);
            cgst_paise = cgst_paise.saturating_add(g.cgst_paise);
            sgst_paise = sgst_paise.saturating_add(g.sgst_paise);
            igst_paise = igst_paise.saturating_add(g.igst_paise);
        }
        let total_tax_paise = cgst_paise.saturating_add(sgst_paise).saturating_add(igst_paise);
        let round_qty = |q: f64| (q * 1000.0).round() / 1000.0;
        let gst_slabs: Vec<GstSlabReportRow> = slabs.into_values().collect();
        let mut hsn_summary: Vec<HsnSummaryRow> = hsns.into_values().flatten().collect();
        hsn_summary.sort_by(|a, b| a.hsn_code.cmp(&b.hsn_code).then(a.gst_rate_bps.cmp(&b.gst_rate_bps)));
        for h in &mut hsn_summary {
            h.total_qty = round_qty(h.total_qty);
        }
        let mut top_products: Vec<TopProductRow> = tops.into_values().filter(|t| t.qty_sold > 0.0005).collect();
        top_products.sort_by(|a, b| b.revenue_paise.cmp(&a.revenue_paise).then_with(|| a.sku.cmp(&b.sku)));
        top_products.truncate(10);
        for t in &mut top_products {
            t.qty_sold = round_qty(t.qty_sold);
        }

        let mut daily_stmt = conn.prepare(&format!(
            "SELECT SUBSTR(s.created_at, 1, 10) AS d, COUNT(*), COALESCE(SUM(s.grand_total_paise),0)
             FROM sales s
             WHERE s.status IN ('completed', 'refunded') AND {}
             GROUP BY d",
            in_period
        ))?;
        // A day with only credit notes has tax but no bills.
        let mut days: BTreeMap<String, DailyBreakdownRow> = day_tax
            .into_iter()
            .map(|(date, tax_paise)| (date.clone(), DailyBreakdownRow { date, bill_count: 0, gross_sales_paise: 0, tax_paise }))
            .collect();
        let mut rows = daily_stmt.query(params![from_ts, to_next, first_id, last_id])?;
        while let Some(r) = rows.next()? {
            let date: String = r.get(0)?;
            let day = days
                .entry(date.clone())
                .or_insert_with(|| DailyBreakdownRow { date, bill_count: 0, gross_sales_paise: 0, tax_paise: 0 });
            day.bill_count = r.get(1)?;
            day.gross_sales_paise = r.get(2)?;
        }
        let daily_breakdown: Vec<DailyBreakdownRow> = days.into_values().collect();

        let low_stock_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM products WHERE active = 1 AND stock_qty <= low_stock_threshold",
            [],
            |r| r.get(0),
        )?;

        let avg_bill_paise = if bill_count > 0 {
            gross_sales_paise / bill_count
        } else {
            0
        };

        let paid_from_installments: i64 = conn.query_row(
            "SELECT COALESCE(SUM(amount_paise), 0)
             FROM expense_payments
             WHERE paid_at BETWEEN ?1 AND ?2 || '~'
               AND COALESCE(voided_at, '') = ''",
            params![from, to],
            |r| r.get(0),
        )?;
        let legacy_paid_expenses: i64 = conn.query_row(
            "SELECT COALESCE(SUM(e.paid_amount_paise), 0)
             FROM expenses e
             WHERE e.expense_date BETWEEN ?1 AND ?2
               AND COALESCE(e.active, 1) = 1
               AND NOT EXISTS (SELECT 1 FROM expense_payments ep WHERE ep.expense_id = e.id AND COALESCE(ep.voided_at, '') = '')",
            params![from, to],
            |r| r.get(0),
        )?;
        let paid_stock_purchases: i64 = conn.query_row(
            "SELECT COALESCE(SUM(amount_paise), 0)
             FROM stock_purchase_payments
             WHERE paid_at BETWEEN ?1 AND ?2 || '~'
               AND COALESCE(voided_at, '') = ''",
            params![from, to],
            |r| r.get(0),
        )?;
        let paid_supplier_direct: i64 = conn.query_row(
            "SELECT COALESCE(SUM(amount_paise), 0)
             FROM supplier_payments
             WHERE paid_at BETWEEN ?1 AND ?2 || '~'
               AND COALESCE(voided_at, '') = ''
               AND COALESCE(is_historical, 0) = 0",
            params![from, to],
            |r| r.get(0),
        )?;
        let total_expenses_paise = paid_from_installments + legacy_paid_expenses + paid_stock_purchases + paid_supplier_direct;
        let pending_exp_due: i64 = conn.query_row(
            "SELECT COALESCE(SUM(balance_due_paise), 0)
             FROM expenses
             WHERE balance_due_paise > 0 AND COALESCE(active, 1) = 1",
            [],
            |r| r.get(0),
        )?;
        let pending_po_due: i64 = conn.query_row(
            "SELECT COALESCE(SUM(balance_due_paise), 0)
             FROM stock_purchases
             WHERE balance_due_paise > 0 AND status != 'voided'",
            [],
            |r| r.get(0),
        )?;
        let pending_sup_opening_due: i64 = conn.query_row(
            "SELECT COALESCE(SUM(CASE WHEN net > 0 THEN net ELSE 0 END), 0)
             FROM (
                 SELECT COALESCE(s.opening_balance_paise, 0) - COALESCE((
                     SELECT SUM(sp.amount_paise) FROM supplier_payments sp
                     WHERE sp.supplier_id = s.id AND COALESCE(sp.voided_at, '') = ''
                 ), 0) AS net
                 FROM suppliers s
                 WHERE COALESCE(s.active, 1) = 1
             )",
            [],
            |r| r.get(0),
        )?;
        let pending_po_due = pending_po_due + pending_sup_opening_due;
        let pending_expense_due_paise = pending_exp_due + pending_po_due;
        let customer_receivable_paise: i64 = conn.query_row(
            "SELECT COALESCE(SUM(balance_due_paise), 0)
             FROM sales
             WHERE status = 'completed' AND balance_due_paise > 0",
            [],
            |r| r.get(0),
        )?;
        let opening_receivable_paise: i64 = conn.query_row(
            "SELECT (SELECT COALESCE(SUM(opening_balance_paise), 0) FROM customers)
                  - (SELECT COALESCE(SUM(amount_paise), 0) FROM customer_payments WHERE voided_at = '')",
            [],
            |r| r.get(0),
        )?;
        let customer_receivable_paise = customer_receivable_paise.saturating_add(opening_receivable_paise);
        // Cash-basis net cash flow: actual money collected (already net of sale_payments refunds) minus expenses paid.
        let total_collected_net = cash_paise
            .saturating_add(upi_paise)
            .saturating_add(card_paise)
            .saturating_add(bank_paise);
        let net_cash_flow_paise = total_collected_net.saturating_sub(total_expenses_paise);

        Ok(SalesReport {
            from_date: from,
            to_date: to,
            bill_count,
            refund_count,
            gross_sales_paise,
            discount_paise,
            taxable_paise,
            cgst_paise,
            sgst_paise,
            igst_paise,
            total_tax_paise,
            round_off_paise,
            cash_paise,
            upi_paise,
            card_paise,
            bank_paise,
            void_count,
            refund_total_paise,
            cash_refunds_paise,
            returns_total_paise,
            total_expenses_paise,
            pending_expense_due_paise,
            customer_receivable_paise,
            net_cash_flow_paise,
            avg_bill_paise,
            gst_slabs,
            hsn_summary,
            top_products,
            daily_breakdown,
            low_stock_count,
        })
    }

    fn effective_backup_dir(&self, override_dir: &str, conn: &Connection) -> PathBuf {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
        let configured: String = conn
            .query_row("SELECT value FROM settings WHERE key = 'backup_dir'", [], |r| r.get(0))
            .unwrap_or_default();
        if !configured.trim().is_empty() {
            return PathBuf::from(configured.trim());
        }
        Self::default_backup_dir(Path::new(&self.db_path))
    }

    fn read_backup_config(&self, conn: &Connection) -> BackupConfig {
        let get_k = |k: &str| -> String {
            conn.query_row("SELECT value FROM settings WHERE key = ?", [k], |r| r.get(0))
                .unwrap_or_default()
        };
        let auto_raw = get_k("backup_auto_enabled");
        let auto_enabled = !matches!(auto_raw.trim(), "false" | "0");
        let backup_dir = get_k("backup_dir").trim().to_string();
        let retention_days = get_k("backup_retention_days")
            .trim()
            .parse::<i64>()
            .unwrap_or(30)
            .clamp(1, 365);
        let last_date = get_k("backup_last_date").trim().to_string();
        let last_status = get_k("backup_last_status").trim().to_string();
        let has_password = Self::load_backup_header(conn).is_some();
        let effective_dir = self
            .effective_backup_dir("", conn)
            .to_string_lossy()
            .to_string();
        BackupConfig {
            auto_enabled,
            backup_dir,
            effective_dir,
            retention_days,
            last_date,
            last_status,
            has_password,
        }
    }

    const BACKUP_HEADER_KEY: &'static str = "backup_key_header";

    fn load_backup_header(conn: &Connection) -> Option<Vec<u8>> {
        let stored: String = conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [Self::BACKUP_HEADER_KEY], |r| r.get(0))
            .ok()?;
        hex::decode(stored).ok().filter(|h| h.len() == crypto::BACKUP_HEADER_LEN)
    }

    fn store_backup_header(conn: &Connection, header: &[u8]) -> PosResult<()> {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![Self::BACKUP_HEADER_KEY, hex::encode(header)],
        )?;
        Ok(())
    }

    fn check_new_backup_password(password: &str, may_be_empty: bool) -> PosResult<()> {
        if (password.is_empty() && may_be_empty) || password.len() >= 8 {
            return Ok(());
        }
        Err(PosError::Validation("Backup password must be at least 8 characters".into()))
    }

    /// `None` when no backup password is wanted, or for a database that lives only in memory.
    fn new_backup_header(&self, password: &str) -> PosResult<Option<Vec<u8>>> {
        match self.enc_key {
            Some(ref key) if !password.is_empty() => Ok(Some(crypto::new_backup_header(key, password)?)),
            _ => Ok(None),
        }
    }

    /// From now on backups can also be opened on another computer with this password. Backups made
    /// earlier are not changed.
    pub fn set_backup_password(&self, token: &str, own_password: &str, backup_password: &str) -> PosResult<BackupConfig> {
        let (su, stored) = {
            let conn = self.lock();
            let su = Self::require_super_admin(&conn, token)?;
            let stored = Self::password_hash_of(&conn, &su)?;
            (su, stored)
        };
        let backup_password = backup_password.trim();
        Self::check_new_backup_password(backup_password, false)?;
        self.confirm_password(&su, &stored, own_password, "Incorrect Super Admin password")?;
        let header = self
            .new_backup_header(backup_password)?
            .ok_or_else(|| PosError::Validation("Cannot back up an in-memory database".into()))?;

        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        Self::store_backup_header(&tx, &header)?;
        // Today's automatic backup is made again, so that it opens with the new password.
        tx.execute("DELETE FROM settings WHERE key = 'backup_last_date'", [])?;
        Self::log_activity(
            &tx,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "BACKUP_PASSWORD_SET",
            "backup",
            "config",
            "Set the backup password",
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        let filename = format!("tilvo_backup_daily_{}.db.enc", Self::today_str());
        let dir = self.effective_backup_dir("", &conn);
        if self.read_backup_config(&conn).auto_enabled && dir.join(&filename).is_file() {
            self.write_encrypted_backup_file(&conn, &dir, &filename)?;
        }
        Ok(self.read_backup_config(&conn))
    }

    fn classify_backup_kind(filename: &str) -> &'static str {
        let lower = filename.to_ascii_lowercase();
        if lower.starts_with("tilvo_backup_daily_") {
            "daily"
        } else if lower.starts_with("tilvo_backup_pre_restore_") {
            "pre-restore"
        } else if lower.starts_with("retail_pos_backup_") || lower.starts_with("tilvo_backup_manual_") {
            "manual"
        } else {
            "backup"
        }
    }

    fn validate_backup_filename(raw: &str) -> PosResult<String> {
        let name = raw.trim();
        if name.is_empty()
            || name.contains('/')
            || name.contains('\\')
            || name.contains("..")
            || name.contains(':')
            || name.contains('\0')
            || !name.to_ascii_lowercase().ends_with(".db.enc")
        {
            return Err(PosError::Validation("Invalid backup filename".into()));
        }
        Ok(name.to_string())
    }

    fn is_live_db_path(&self, candidate: &Path) -> bool {
        if self.db_path == ":memory:" {
            return false;
        }
        let live = Path::new(&self.db_path);
        match (live.canonicalize(), candidate.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => live == candidate,
        }
    }

    fn export_activity_logs_to_dir(&self, conn: &Connection, target_dir: &Path) {
        let logs_dir = target_dir.join("logs");
        if let Err(e) = std::fs::create_dir_all(&logs_dir) {
            eprintln!("Failed to create backup logs folder {}: {}", logs_dir.display(), e);
            return;
        }
        let mut stmt = match conn.prepare(
            "SELECT id, created_at, username, role, action, entity_type, entity_id, details
             FROM activity_logs ORDER BY id DESC LIMIT 200000",
        ) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Failed to query activity logs for backup export: {}", e);
                return;
            }
        };
        let rows: Vec<Vec<String>> = match stmt.query_map([], |r| {
            Ok(vec![
                r.get::<_, i64>(0)?.to_string(),
                r.get::<_, String>(1)?,
                Self::csv_safe(r.get::<_, String>(2)?),
                Self::csv_safe(r.get::<_, String>(3)?),
                Self::csv_safe(r.get::<_, String>(4)?),
                Self::csv_safe(r.get::<_, String>(5)?),
                Self::csv_safe(r.get::<_, String>(6)?),
                Self::csv_safe(r.get::<_, String>(7)?),
            ])
        }) {
            Ok(mapped) => mapped.filter_map(|x| x.ok()).collect(),
            Err(e) => {
                eprintln!("Failed to map activity logs for backup export: {}", e);
                return;
            }
        };
        let mut wtr = csv::Writer::from_writer(Vec::new());
        if let Err(e) = wtr.write_record([
            "id",
            "timestamp",
            "username",
            "role",
            "action",
            "entity_type",
            "entity_id",
            "details",
        ]) {
            eprintln!("Failed to write activity CSV header: {}", e);
            return;
        }
        for row in rows {
            if let Err(e) = wtr.write_record(row) {
                eprintln!("Failed to write activity CSV row: {}", e);
                return;
            }
        }
        match wtr.into_inner() {
            Ok(bytes) => {
                let today = Self::today_str();
                if let Err(e) = crypto::atomic_write(&logs_dir.join("user_activity_logs.csv"), &bytes) {
                    eprintln!("Failed to write user_activity_logs.csv: {}", e);
                }
                if let Err(e) = crypto::atomic_write(
                    &logs_dir.join(format!("tilvo_activity_{}.csv", today)),
                    &bytes,
                ) {
                    eprintln!("Failed to write dated activity CSV: {}", e);
                }
            }
            Err(e) => eprintln!("Failed to finalize activity CSV: {}", e),
        }
        // Copy tilvosmartbills.log into the separate logs/ folder alongside user activity logs
        if self.db_path != ":memory:" {
            if let Some(parent) = Path::new(&self.db_path).parent() {
                let src_log = parent.join("tilvosmartbills.log");
                if src_log.is_file() {
                    if let Err(e) = std::fs::copy(&src_log, logs_dir.join("tilvosmartbills.log")) {
                        eprintln!("Failed to copy tilvosmartbills.log to backup logs folder: {}", e);
                    }
                }
            }
        }
    }

    fn write_encrypted_backup_file(
        &self,
        conn: &Connection,
        target_dir: &Path,
        filename: &str,
    ) -> PosResult<PathBuf> {
        if self.db_path == ":memory:" {
            return Err(PosError::Validation(
                "Cannot back up an in-memory database".into(),
            ));
        }
        self.refuse_if_stale()?;
        std::fs::create_dir_all(target_dir)?;
        let Some(ref key) = self.enc_key else {
            return Err(PosError::Validation("No encryption key active".into()));
        };
        crypto::remove_leftovers(target_dir, "tilvo_backup_", Duration::from_secs(24 * 60 * 60));
        let out_path = target_dir.join(filename);
        datafile::write_backup(key, Self::load_backup_header(conn).as_deref(), &out_path, &ramdb::guard(&*Self::ram_store(conn)?))?;
        // Per store rule 7: keep user activity logs & app logs synced in separate <backup_dir>/logs/
        self.export_activity_logs_to_dir(conn, target_dir);
        Ok(out_path)
    }

    fn prune_dir_by_date_prefix(dir: &Path, retention_days: i64, prefixes: &[(&str, &str)]) {
        let keep_days = retention_days.max(1);
        let today = Local::now().date_naive();
        for (pfx, sfx) in prefixes {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            let mut dated: Vec<(chrono::NaiveDate, PathBuf)> = entries
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let date = name.strip_prefix(pfx)?.strip_suffix(sfx)?;
                    let date = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
                    Some((date, entry.path()))
                })
                .collect();
            dated.sort_by(|a, b| b.0.cmp(&a.0));
            for (file_date, path) in dated.into_iter().skip(MIN_DAILY_BACKUPS) {
                if (today - file_date).num_days() > keep_days {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }

    fn prune_daily_backups(dir: &Path, retention_days: i64) {
        Self::prune_dir_by_date_prefix(
            dir,
            retention_days,
            &[
                ("tilvo_backup_daily_", ".db.enc"),
                ("tilvo_activity_", ".csv"),
            ],
        );
        Self::prune_dir_by_date_prefix(
            &dir.join("logs"),
            retention_days,
            &[("tilvo_activity_", ".csv")],
        );
    }

    pub fn get_backup_config(&self, token: &str) -> PosResult<BackupConfig> {
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        Ok(self.read_backup_config(&conn))
    }

    pub fn save_backup_config(
        &self,
        token: &str,
        req: SaveBackupConfigRequest,
    ) -> PosResult<BackupConfig> {
        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        let retention = req.retention_days.clamp(1, 365);
        let dir = req.backup_dir.trim();
        if !dir.is_empty() && self.db_path != ":memory:" {
            let candidate = Path::new(dir);
            std::fs::create_dir_all(candidate)?;
            if let Some(live_dir) = Path::new(&self.db_path).parent() {
                let same_dir = match (candidate.canonicalize(), live_dir.canonicalize()) {
                    (Ok(a), Ok(b)) => {
                        if cfg!(target_os = "windows") {
                            a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
                        } else {
                            a == b
                        }
                    }
                    _ => candidate == live_dir,
                };
                if same_dir {
                    return Err(PosError::Validation(
                        "Backup folder cannot be the same directory as the live database".into(),
                    ));
                }
            }
            // Verify folder is writable
            let nonce = try_random_hex(4)
                .map_err(|e| PosError::Validation(format!("RNG error: {}", e)))?;
            let probe = candidate.join(format!(".write_test_{}", nonce));
            std::fs::write(&probe, b"ok").map_err(|e| {
                PosError::Validation(format!("Backup folder is not writable: {}", e))
            })?;
            let _ = std::fs::remove_file(&probe);
        }
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_auto_enabled', ?)",
            [if req.auto_enabled { "true" } else { "false" }],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_dir', ?)",
            [dir],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_retention_days', ?)",
            [retention.to_string()],
        )?;
        Self::log_activity(
            &tx,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "BACKUP_CONFIG_UPDATE",
            "backup",
            "config",
            &format!("Updated backup config (auto={}, retention={}d)", req.auto_enabled, retention),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(self.read_backup_config(&conn))
    }

    /// Creates today's scheduled encrypted daily backup if enabled and not yet created today.
    pub fn run_scheduled_backup_if_due(&self) -> PosResult<Option<String>> {
        // An empty shop is not worth a backup, and it would count as today's.
        if self.db_path == ":memory:" || self.needs_setup()? {
            return Ok(None);
        }
        let mut conn = self.lock();
        let cfg = self.read_backup_config(&conn);
        if !cfg.auto_enabled {
            return Ok(None);
        }
        let today = Self::today_str();
        let target_dir = self.effective_backup_dir("", &conn);
        let filename = format!("tilvo_backup_daily_{}.db.enc", today);
        let out_path = target_dir.join(&filename);
        if cfg.last_date == today && out_path.is_file() {
            return Ok(None);
        }
        // An existing file only counts if it can really be opened; otherwise it is written again.
        let readable = |path: &Path| -> bool {
            self.enc_key.as_ref().map_or(false, |key| {
                datafile::is_readable(key, path)
            })
        };
        if readable(&out_path) {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_last_date', ?)",
                [&today],
            )?;
            let status = format!("Daily backup present ({})", filename);
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_last_status', ?)",
                [&status],
            )?;
            self.persist_or_reload(&mut conn)?;
            Self::prune_daily_backups(&target_dir, cfg.retention_days);
            return Ok(None);
        }
        match self.write_encrypted_backup_file(&conn, &target_dir, &filename) {
            Ok(created) => {
                let status = format!("Created at {}", Self::now_str());
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_last_date', ?)",
                    [&today],
                )?;
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_last_status', ?)",
                    [&status],
                )?;
                self.persist_or_reload(&mut conn)?;
                Self::prune_daily_backups(&target_dir, cfg.retention_days);
                Ok(Some(created.to_string_lossy().to_string()))
            }
            Err(e) => {
                // The chosen folder is often a USB or network drive. Keep a copy on this computer.
                let local_dir = Self::default_backup_dir(Path::new(&self.db_path));
                let has_local = local_dir != target_dir
                    && (readable(&local_dir.join(&filename))
                        || self.write_encrypted_backup_file(&conn, &local_dir, &filename).is_ok());
                if has_local {
                    Self::prune_daily_backups(&local_dir, cfg.retention_days);
                }
                let status = format!(
                    "Failed at {}: {}{}",
                    Self::now_str(),
                    e,
                    if has_local { ". Saved on this computer instead" } else { "" }
                );
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_last_status', ?)",
                    [&status],
                );
                let _ = self.persist_or_reload(&mut conn);
                Err(e)
            }
        }
    }

    pub fn backup_database(&self, token: &str, dest_dir: &str) -> PosResult<String> {
        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        let stamp = Local::now().format("%Y%m%d_%H%M%S_%3f").to_string();
        let target_dir = self.effective_backup_dir(dest_dir, &conn);
        let filename = format!("tilvo_backup_manual_{}.db.enc", stamp);
        let out_path = self.write_encrypted_backup_file(&conn, &target_dir, &filename)?;
        Self::log_activity(
            &conn,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "BACKUP_CREATE",
            "backup",
            &filename,
            &format!("Created manual encrypted backup '{}'", filename),
        );
        let _ = self.persist_or_reload(&mut conn);
        Ok(out_path.to_string_lossy().to_string())
    }

    pub fn list_backups(&self, token: &str) -> PosResult<Vec<BackupEntry>> {
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let dir = self.effective_backup_dir("", &conn);
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut items: Vec<(u64, BackupEntry)> = Vec::new();
        let Ok(read_dir) = std::fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            if self.is_live_db_path(&path) {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let filename = entry.file_name().to_string_lossy().to_string();
            if !filename.to_ascii_lowercase().ends_with(".db.enc") {
                continue;
            }
            let modified_sys = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            let sort_key = modified_sys
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let dt: chrono::DateTime<Local> = modified_sys.into();
            let modified_at = dt.format("%Y-%m-%d %H:%M:%S").to_string();
            items.push((
                sort_key,
                BackupEntry {
                    kind: Self::classify_backup_kind(&filename).to_string(),
                    full_path: path.to_string_lossy().to_string(),
                    size_bytes: meta.len(),
                    modified_at,
                    filename,
                },
            ));
        }
        items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.filename.cmp(&a.1.filename)));
        Ok(items.into_iter().map(|(_, e)| e).collect())
    }

    pub fn delete_backup(&self, token: &str, filename: &str) -> PosResult<()> {
        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        let safe_name = Self::validate_backup_filename(filename)?;
        let dir = self.effective_backup_dir("", &conn);
        let path = dir.join(&safe_name);
        if self.is_live_db_path(&path) {
            return Err(PosError::Forbidden(
                "Refusing to delete the live database file".into(),
            ));
        }
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|_| PosError::NotFound("Backup file not found".into()))?;
        if !meta.file_type().is_file() {
            return Err(PosError::Forbidden("Refusing to delete non-regular file".into()));
        }
        std::fs::remove_file(&path)?;
        Self::log_activity(
            &conn,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "BACKUP_DELETE",
            "backup",
            &safe_name,
            &format!("Deleted backup '{}'", safe_name),
        );
        let _ = self.persist_or_reload(&mut conn);
        Ok(())
    }

    /// Decrypts a backup and checks that this app can use it. Also returns the header under which
    /// this computer can keep using the backup's password.
    fn open_backup(
        &self,
        backup: impl std::io::Read,
        size: u64,
        backup_password: Option<&str>,
    ) -> PosResult<(Connection, Option<Vec<u8>>)> {
        let Some(ref key) = self.enc_key else {
            return Err(PosError::Validation("No encryption key active".into()));
        };

        // Decrypt and verify SQLite integrity before modifying the live DB
        let password = backup_password.map(str::trim).filter(|p| !p.is_empty());
        let (store, header) = datafile::open_backup(key, backup, size, password)?;
        let restored_conn = ramdb::connect(store)?;
        let integrity: String = restored_conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap_or_else(|_| "failed".to_string());
        if !integrity.eq_ignore_ascii_case("ok") {
            return Err(PosError::Validation(format!(
                "Backup failed integrity check: {}",
                integrity
            )));
        }

        // Check schema version and edition compatibility if recorded in the backup
        if let Ok(ver_str) = restored_conn.query_row::<String, _, _>(
            "SELECT value FROM settings WHERE key = 'schema_version'",
            [],
            |r| r.get(0),
        ) {
            if let Ok(ver) = ver_str.trim().parse::<u32>() {
                if ver > crate::db::CURRENT_SCHEMA_VERSION {
                    return Err(PosError::Validation(format!(
                        "Backup uses newer schema v{} (this app supports up to v{})",
                        ver,
                        crate::db::CURRENT_SCHEMA_VERSION
                    )));
                }
            }
        }
        if let Ok(bk_edition) = restored_conn.query_row::<String, _, _>(
            "SELECT value FROM settings WHERE key = 'app_edition'",
            [],
            |r| r.get(0),
        ) {
            let expected_edition = if self.demo_mode { "demo" } else { "retail" };
            let normalized = bk_edition.trim().to_ascii_lowercase();
            if !normalized.is_empty() && normalized != expected_edition {
                return Err(PosError::Validation(format!(
                    "Edition mismatch: cannot restore a '{}' backup into a '{}' database",
                    normalized, expected_edition
                )));
            }
        }
        Ok((restored_conn, header))
    }

    /// Fills a new installation from a backup, for example after the old computer broke down.
    /// Only possible while the shop is not set up yet, so it can never replace existing records.
    pub fn restore_at_setup(&self, blob: &[u8], backup_password: &str) -> PosResult<()> {
        if self.db_path == ":memory:" {
            return Err(PosError::Validation("Cannot restore an in-memory database".into()));
        }
        if !self.needs_setup()? {
            return Err(PosError::Conflict("Store setup is already completed".into()));
        }
        let (restored, header) = self.open_backup(blob, blob.len() as u64, Some(backup_password))?;
        let staff: i64 = restored.query_row("SELECT COUNT(*) FROM users WHERE role != 'superadmin'", [], |r| r.get(0))?;
        if staff == 0 {
            return Err(PosError::Validation("This backup holds no shop: it was made before the store was set up".into()));
        }
        Self::upgrade_schema(&restored, self.demo_mode)?;
        restored.execute("DELETE FROM sessions", [])?;
        // The old computer's folder may not exist here.
        restored.execute(
            "DELETE FROM settings WHERE key IN ('backup_dir', 'backup_last_date', 'backup_last_status', 'backup_key_header')",
            [],
        )?;
        if let Some(header) = header {
            Self::store_backup_header(&restored, &header)?;
        }
        Self::log_activity(&restored, None, "setup", "system", "BACKUP_RESTORE", "backup", "", "Restored this shop from a backup during first setup");

        let mut conn = self.lock();
        let staff_now: i64 = conn.query_row("SELECT COUNT(*) FROM users WHERE role != 'superadmin'", [], |r| r.get(0))?;
        if staff_now > 0 {
            return Err(PosError::Conflict("Store setup is already completed".into()));
        }
        self.persist(&restored)?;
        *conn = restored;
        Ok(())
    }

    /// Password-protected restore strictly restricted to Super Admin.
    /// Verifies PBKDF2 outside lock, decrypts, integrity-checks, verifies schema/edition BEFORE
    /// touching the live DB, preserves active backup/update settings, clears old sessions, and
    /// rolls back RAM state if disk persistence fails.
    pub fn restore_database(&self, token: &str, filename: &str, password: &str) -> PosResult<String> {
        self.restore_database_with(token, filename, password, None)
    }

    /// `backup_password` is only needed for a backup made on another computer.
    pub fn restore_database_with(
        &self,
        token: &str,
        filename: &str,
        password: &str,
        backup_password: Option<&str>,
    ) -> PosResult<String> {
        if password.is_empty() {
            return Err(PosError::Forbidden(
                "Super Admin password is required to restore a database backup".into(),
            ));
        }
        let (su, pw_hash) = {
            let conn = self.lock();
            let su = Self::require_super_admin(&conn, token)?;
            let pw_hash: String = conn.query_row(
                "SELECT password_hash FROM users WHERE id = ?1",
                params![su.id],
                |r| r.get(0),
            )?;
            (su, pw_hash)
        };
        self.confirm_password(&su, &pw_hash, password, "Incorrect Super Admin password")?;
        if self.db_path == ":memory:" {
            return Err(PosError::Validation(
                "Cannot restore an in-memory database".into(),
            ));
        }
        let safe_name = Self::validate_backup_filename(filename)?;
        let mut conn = self.lock();
        // Re-verify caller is still an active superadmin after reacquiring lock
        let _ = Self::require_super_admin(&conn, token)?;
        let dir = self.effective_backup_dir("", &conn);
        let backup_path = dir.join(&safe_name);
        if self.is_live_db_path(&backup_path) {
            return Err(PosError::Validation("Cannot restore the live database onto itself".into()));
        }
        let meta = std::fs::symlink_metadata(&backup_path)
            .map_err(|_| PosError::NotFound("Selected backup file not found".into()))?;
        if !meta.file_type().is_file() {
            return Err(PosError::Validation("Selected backup is not a regular file".into()));
        }
        let (restored_conn, backup_header) = self.open_backup(std::fs::File::open(&backup_path)?, meta.len(), backup_password)?;

        // Snapshot active backup & update settings so restore does not silently alter schedules
        let preserved_keys = [
            "backup_auto_enabled",
            "backup_dir",
            "backup_retention_days",
            Self::BACKUP_HEADER_KEY,
            "update_auto_check",
            "update_skipped_version",
            "update_repo",
            "update_github_token",
        ];
        let mut preserved: Vec<(String, String)> = Vec::new();
        for k in preserved_keys {
            if let Ok(v) = conn.query_row::<String, _, _>(
                "SELECT value FROM settings WHERE key = ?1",
                [k],
                |r| r.get(0),
            ) {
                preserved.push((k.to_string(), v));
            }
        }

        // Safety backup before swap
        let stamp = Local::now().format("%Y%m%d_%H%M%S_%3f").to_string();
        let pre_name = format!("tilvo_backup_pre_restore_{}.db.enc", stamp);
        let pre_path = self.write_encrypted_backup_file(&conn, &dir, &pre_name)?;

        // Ensure schema migrations & build-time su-admin remain present after restore
        if let Err(e) = Self::upgrade_schema(&restored_conn, self.demo_mode) {
            let _ = std::fs::remove_file(&pre_path);
            return Err(e);
        }
        // A header from another computer only works here once it is wrapped for this one.
        restored_conn.execute("DELETE FROM settings WHERE key = ?1", [Self::BACKUP_HEADER_KEY])?;
        if let Some(header) = backup_header {
            Self::store_backup_header(&restored_conn, &header)?;
        }
        for (k, v) in preserved {
            restored_conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![k, v],
            )?;
        }

        // Invalidate ALL pre-backup sessions so revoked/disabled tokens cannot resurrect
        restored_conn.execute("DELETE FROM sessions", [])?;

        // Re-bind the caller's session strictly by matching superadmin username in the restored DB
        let restored_su_id: Option<i64> = restored_conn
            .query_row(
                "SELECT id FROM users WHERE username = ?1 AND role = 'superadmin' AND active = 1",
                params![su.username],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(uid) = restored_su_id {
            restored_conn.execute(
                "INSERT OR REPLACE INTO sessions (token, user_id, created_at) VALUES (?1, ?2, ?3)",
                params![token.trim(), uid, Self::now_str()],
            )?;
        }
        Self::log_activity(
            &restored_conn,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "BACKUP_RESTORE",
            "backup",
            &safe_name,
            &format!("Restored database from '{}' (pre-restore: {})", safe_name, pre_name),
        );

        // Save before swapping: if that fails, the live database and its file stay as they are.
        self.persist(&restored_conn)?;
        *conn = restored_conn;
        Ok(pre_path.to_string_lossy().to_string())
    }

    // -------------------------------------------------------------------------
    // Bug Reports & Feedback (all users submit & see own; su-admin sees all)
    // -------------------------------------------------------------------------

    pub fn log_system_activity(
        &self,
        token: &str,
        action: &str,
        entity_type: &str,
        entity_id: &str,
        details: &str,
    ) -> PosResult<()> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            action,
            entity_type,
            entity_id,
            details,
        );
        tx.commit()?;
        let _ = self.persist_or_reload(&mut conn);
        Ok(())
    }

    pub fn submit_feedback(&self, token: &str, req: SubmitFeedbackRequest) -> PosResult<FeedbackEntry> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let title = req.title.trim().to_string();
        let description = req.description.trim().to_string();
        if title.is_empty() {
            return Err(PosError::Validation("Title is required".into()));
        }
        if description.is_empty() {
            return Err(PosError::Validation("Description is required".into()));
        }
        let kind = match req.kind.trim().to_ascii_lowercase().as_str() {
            "feedback" => "feedback",
            "feature" => "feature",
            _ => "bug",
        }
        .to_string();
        let page_context: String = req.page_context.trim().chars().take(120).collect();
        let app_version: String = req.app_version.trim().chars().take(40).collect();
        let title: String = title.chars().take(160).collect();
        let description: String = description.chars().take(4000).collect();
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO feedback (kind, title, description, page_context, app_version, user_id, username, user_role, status, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'open', ?9)",
            params![
                kind,
                title,
                description,
                page_context,
                app_version,
                user.id,
                user.username,
                user.role.as_str(),
                now
            ],
        )?;
        let id = tx.last_insert_rowid();
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "FEEDBACK_SUBMIT",
            "feedback",
            &id.to_string(),
            &format!("Submitted {}: {}", kind, title),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(FeedbackEntry {
            id,
            kind,
            title,
            description,
            page_context,
            app_version,
            user_id: Some(user.id),
            username: user.username,
            user_role: user.role.as_str().to_string(),
            status: "open".to_string(),
            created_at: now,
        })
    }

    pub fn list_feedback(&self, token: &str) -> PosResult<Vec<FeedbackEntry>> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let (sql, is_su) = if user.role.is_super_admin() {
            (
                "SELECT id, kind, title, description, page_context, app_version, user_id, username, user_role, status, created_at
                 FROM feedback ORDER BY id DESC LIMIT 300",
                true,
            )
        } else {
            (
                "SELECT id, kind, title, description, page_context, app_version, user_id, username, user_role, status, created_at
                 FROM feedback WHERE user_id = ?1 ORDER BY id DESC LIMIT 100",
                false,
            )
        };
        let mut stmt = conn.prepare(sql)?;
        let map_row = |r: &rusqlite::Row<'_>| {
            Ok(FeedbackEntry {
                id: r.get(0)?,
                kind: r.get(1)?,
                title: r.get(2)?,
                description: r.get(3)?,
                page_context: r.get(4)?,
                app_version: r.get(5)?,
                user_id: r.get(6)?,
                username: r.get(7)?,
                user_role: r.get(8)?,
                status: r.get(9)?,
                created_at: r.get(10)?,
            })
        };
        let rows = if is_su {
            stmt.query_map([], map_row)?.collect::<Result<Vec<_>, _>>()?
        } else {
            stmt.query_map(params![user.id], map_row)?
                .collect::<Result<Vec<_>, _>>()?
        };
        Ok(rows)
    }

    pub fn update_feedback_status(
        &self,
        token: &str,
        req: UpdateFeedbackStatusRequest,
    ) -> PosResult<()> {
        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        let status = match req.status.trim().to_ascii_lowercase().as_str() {
            "open" => "open",
            "resolved" => "resolved",
            _ => {
                return Err(PosError::Validation(
                    "Invalid feedback status (use 'open' or 'resolved')".into(),
                ));
            }
        };
        let tx = conn.unchecked_transaction()?;
        let affected = tx.execute(
            "UPDATE feedback SET status = ?1 WHERE id = ?2",
            params![status, req.id],
        )?;
        if affected == 0 {
            return Err(PosError::NotFound("Report not found".into()));
        }
        Self::log_activity(
            &tx,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "FEEDBACK_STATUS",
            "feedback",
            &req.id.to_string(),
            &format!("Marked feedback #{} as {}", req.id, status),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    pub fn delete_feedback(&self, token: &str, id: i64) -> PosResult<()> {
        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        let affected = tx.execute("DELETE FROM feedback WHERE id = ?1", params![id])?;
        if affected == 0 {
            return Err(PosError::NotFound("Report not found".into()));
        }
        Self::log_activity(
            &tx,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "FEEDBACK_DELETE",
            "feedback",
            &id.to_string(),
            &format!("Deleted feedback #{}", id),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // User Activity Logs (Super Admin)
    // -------------------------------------------------------------------------

    pub fn list_activity_logs(
        &self,
        token: &str,
        username: Option<&str>,
        action: Option<&str>,
        from_date: Option<&str>,
        to_date: Option<&str>,
        limit: i64,
    ) -> PosResult<Vec<ActivityLogEntry>> {
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let (from_ok, to_ok) = Self::validate_date_range(from_date, to_date)?;
        let mut sql = String::from(
            "SELECT id, user_id, username, role, action, entity_type, entity_id, details, created_at
             FROM activity_logs WHERE 1=1",
        );
        let mut args: Vec<String> = Vec::new();
        if let Some(u) = username.filter(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("all")) {
            sql.push_str(" AND username = ? COLLATE NOCASE");
            args.push(u.trim().to_string());
        }
        if let Some(a) = action.filter(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("all")) {
            sql.push_str(" AND action = ? COLLATE NOCASE");
            args.push(a.trim().to_string());
        }
        if let Some(f) = from_ok {
            sql.push_str(" AND created_at >= ?");
            args.push(format!("{} 00:00:00", f));
        }
        if let Some(t) = to_ok {
            let to_next = chrono::NaiveDate::parse_from_str(&t, "%Y-%m-%d")
                .ok()
                .and_then(|d| d.succ_opt())
                .map(|d| format!("{} 00:00:00", d.format("%Y-%m-%d")))
                .unwrap_or_else(|| format!("{} 23:59:59", t));
            sql.push_str(" AND created_at < ?");
            args.push(to_next);
        }
        sql.push_str(&format!(
            " ORDER BY id DESC LIMIT {}",
            limit.clamp(1, 5000)
        ));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok(ActivityLogEntry {
                id: r.get(0)?,
                user_id: r.get(1)?,
                username: r.get(2)?,
                role: r.get(3)?,
                action: r.get(4)?,
                entity_type: r.get(5)?,
                entity_id: r.get(6)?,
                details: r.get(7)?,
                created_at: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn list_activity_usernames(&self, token: &str) -> PosResult<Vec<String>> {
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT username FROM (
                SELECT username FROM activity_logs WHERE TRIM(username) != ''
                UNION
                SELECT username FROM users WHERE TRIM(username) != ''
             ) ORDER BY username COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    // -------------------------------------------------------------------------
    // Unhandled Exception / Error Report Queue (Task 5)
    // -------------------------------------------------------------------------

    fn row_to_error_report(r: &rusqlite::Row<'_>) -> rusqlite::Result<ErrorReportEntry> {
        Ok(ErrorReportEntry {
            id: r.get(0)?,
            title: r.get(1)?,
            exception_msg: r.get(2)?,
            stack_or_context: r.get(3)?,
            source: r.get(4)?,
            system_info: r.get(5)?,
            log_excerpt: r.get(6)?,
            status: r.get(7)?,
            attempts: r.get(8)?,
            last_error: r.get(9)?,
            issue_url: r.get(10)?,
            created_by: r.get(11)?,
            created_at: r.get(12)?,
            sent_at: r.get(13)?,
        })
    }

    pub fn create_error_report(
        &self,
        token: Option<&str>,
        req: CreateErrorReportRequest,
    ) -> PosResult<ErrorReportEntry> {
        let mut conn = self.lock();
        let created_by = if let Some(tok) = token.filter(|t| !t.trim().is_empty()) {
            Self::require_user(&conn, tok)
                .map(|u| format!("{} ({})", u.username, u.role.as_str()))
                .unwrap_or_else(|_| "unknown".to_string())
        } else {
            "system".to_string()
        };
        let title: String = req.title.trim().chars().take(180).collect();
        let title = if title.is_empty() {
            "Unhandled application error".to_string()
        } else {
            title
        };
        let exception_msg: String = req.exception_msg.trim().chars().take(4000).collect();
        let stack_or_context: String = req.stack_or_context.trim().chars().take(8000).collect();
        let source: String = if req.source.trim().is_empty() {
            "frontend".to_string()
        } else {
            req.source.trim().chars().take(40).collect()
        };
        let system_info: String = req.system_info.trim().chars().take(2000).collect();
        let log_excerpt: String = req.log_excerpt.trim().chars().take(12000).collect();
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO error_reports (title, exception_msg, stack_or_context, source, system_info, log_excerpt, status, attempts, last_error, issue_url, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', 0, '', '', ?7, ?8)",
            params![title, exception_msg, stack_or_context, source, system_info, log_excerpt, created_by, now],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT id, title, exception_msg, stack_or_context, source, system_info, log_excerpt,
                    status, attempts, last_error, issue_url, created_by, created_at, sent_at
             FROM error_reports WHERE id = ?1",
            params![id],
            Self::row_to_error_report,
        )
        .map_err(Into::into)
    }

    pub fn list_error_reports(&self, token: &str) -> PosResult<Vec<ErrorReportEntry>> {
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT id, title, exception_msg, stack_or_context, source, system_info, log_excerpt,
                    status, attempts, last_error, issue_url, created_by, created_at, sent_at
             FROM error_reports ORDER BY id DESC LIMIT 200",
        )?;
        let rows = stmt.query_map([], Self::row_to_error_report)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn pending_error_reports(&self, limit: i64) -> PosResult<Vec<ErrorReportEntry>> {
        let conn = self.lock();
        let mut stmt = conn.prepare(
            "SELECT id, title, exception_msg, stack_or_context, source, system_info, log_excerpt,
                    status, attempts, last_error, issue_url, created_by, created_at, sent_at
             FROM error_reports
             WHERE status = 'pending' AND attempts < 10
             ORDER BY id ASC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 50)], Self::row_to_error_report)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_error_report_admin(&self, token: &str, id: i64) -> PosResult<ErrorReportEntry> {
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        conn.query_row(
            "SELECT id, title, exception_msg, stack_or_context, source, system_info, log_excerpt,
                    status, attempts, last_error, issue_url, created_by, created_at, sent_at
             FROM error_reports WHERE id = ?1",
            params![id],
            Self::row_to_error_report,
        )
        .optional()?
        .ok_or_else(|| PosError::NotFound("Error report not found".into()))
    }

    pub fn update_error_report_delivery(
        &self,
        id: i64,
        status: &str,
        last_error: &str,
        increment_attempt: bool,
    ) -> PosResult<ErrorReportEntry> {
        let mut conn = self.lock();
        let now = Self::now_str();
        let sent_at: Option<&str> = if status == "sent" { Some(&now) } else { None };
        let inc = if increment_attempt { 1 } else { 0 };
        let err_trim: String = last_error.chars().take(600).collect();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE error_reports
             SET status = ?1,
                 attempts = attempts + ?2,
                 last_error = ?3,
                 sent_at = COALESCE(?4, sent_at)
             WHERE id = ?5",
            params![status, inc, err_trim, sent_at, id],
        )?;
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT id, title, exception_msg, stack_or_context, source, system_info, log_excerpt,
                    status, attempts, last_error, issue_url, created_by, created_at, sent_at
             FROM error_reports WHERE id = ?1",
            params![id],
            Self::row_to_error_report,
        )
        .map_err(Into::into)
    }

    pub fn delete_error_report(&self, token: &str, id: i64) -> PosResult<()> {
        let mut conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        let affected = tx.execute("DELETE FROM error_reports WHERE id = ?1", params![id])?;
        if affected == 0 {
            return Err(PosError::NotFound("Error report not found".into()));
        }
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    // -------------------------------------------------------------------------
    // Schema v4: Void, Partial Returns, Staff Refund Requests, Shifts & Day-End
    // -------------------------------------------------------------------------

    fn prop_paise(val: i64, part_qty: f64, full_qty: f64) -> i64 {
        let pm = (part_qty * 1000.0).round() as i128;
        let fm = (full_qty * 1000.0).round() as i128;
        if fm <= 0 || pm <= 0 {
            return 0;
        }
        let v = val as i128;
        let num = v * pm;
        if num >= 0 {
            ((num + fm / 2) / fm) as i64
        } else {
            ((num - fm / 2) / fm) as i64
        }
    }

    pub fn void_sale(&self, token: &str, req: VoidSaleRequest) -> PosResult<SaleRecord> {
        let admin = self.verify_admin_refund_password(token, req.password.as_deref(), "void a bill")?;
        let mut conn = self.lock();
        let sale = Self::fetch_sale_by_id(&conn, req.id)?;
        if sale.status == "voided" {
            return Err(PosError::Conflict("Invoice is already voided".into()));
        }
        if sale.status == "refunded" {
            return Err(PosError::Conflict(
                "Invoice is already refunded; refunded bills cannot be voided".into(),
            ));
        }
        if sale.credit_note_no.is_some() {
            return Err(PosError::Conflict(
                "Invoice has a credit note attached and cannot be voided".into(),
            ));
        }
        let today = Self::today_str();
        let sale_date: String = sale.created_at.chars().take(10).collect();
        if sale_date != today {
            return Err(PosError::Conflict(
                "Only same-day invoices can be voided. Use Refund / Return for previous days.".into(),
            ));
        }
        Self::ensure_day_open(&conn, &today)?;

        let ret_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sale_returns WHERE sale_id = ?1",
            params![sale.id],
            |r| r.get(0),
        )?;
        if ret_count > 0 {
            return Err(PosError::Conflict(
                "Cannot void an invoice that already has partial returns recorded".into(),
            ));
        }

        let now = Self::now_str();
        let reason = req.reason.trim().to_string();
        let tx = conn.unchecked_transaction()?;

        // Reverse all payments actually collected on this sale in sale_payments
        let collected_by_method: Vec<(String, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT payment_method,
                        COALESCE(SUM(CASE WHEN COALESCE(kind,'payment')='refund' THEN -amount_paise ELSE amount_paise END), 0)
                 FROM sale_payments
                 WHERE sale_id = ?1 AND COALESCE(voided_at, '') = ''
                 GROUP BY payment_method",
            )?;
            let rows = stmt
                .query_map(params![sale.id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };
        let mut total_reversed_cash = 0i64;
        for (mname, net_amt) in collected_by_method {
            if net_amt > 0 {
                let pm = if matches!(mname.as_str(), "cash" | "upi" | "card" | "bank") {
                    mname.as_str()
                } else {
                    "cash"
                };
                tx.execute(
                    "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, kind, paid_at, notes, created_by, created_at)
                     VALUES (?1, ?2, ?3, ?4, 'refund', ?5, ?6, ?7, ?8)",
                    params![
                        sale.id,
                        sale.customer_id,
                        net_amt,
                        pm,
                        today,
                        format!("Void {}", sale.invoice_no),
                        admin.display_name,
                        now
                    ],
                )?;
                total_reversed_cash = total_reversed_cash.saturating_add(net_amt);
            }
        }

        let void_tag = if reason.is_empty() {
            format!("[Voided by {} at {}]", admin.display_name, now)
        } else {
            format!("[Voided by {} at {}: {}]", admin.display_name, now, reason)
        };
        let updated_notes = format!("{} {}", sale.notes.trim(), void_tag).trim().to_string();
        tx.execute(
            "UPDATE sales SET
                status = 'voided',
                payment_status = 'voided',
                balance_due_paise = 0,
                refunded_cash_paise = refunded_cash_paise + ?1,
                voided_at = ?2,
                voided_by = ?3,
                void_reason = ?4,
                notes = ?5
             WHERE id = ?6",
            params![
                total_reversed_cash,
                now,
                admin.display_name,
                reason,
                updated_notes,
                sale.id
            ],
        )?;

        for item in &sale.items {
            if let Some(pid) = item.product_id {
                tx.execute(
                    "UPDATE products SET stock_qty = ROUND(stock_qty + ?1, 3), updated_at = ?2 WHERE id = ?3",
                    params![item.qty, now, pid],
                )?;
                tx.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Void Restore', ?3, ?4, ?5)",
                    params![pid, item.qty, sale.invoice_no, admin.display_name, now],
                )?;
            }
        }
        if let Some(cid) = sale.customer_id {
            tx.execute(
                "UPDATE customers SET total_spent_paise = MAX(0, total_spent_paise - ?1) WHERE id = ?2",
                params![sale.grand_total_paise, cid],
            )?;
        }
        tx.execute(
            "UPDATE refund_requests
             SET status = 'rejected', reviewed_by = ?1, reviewed_at = ?2,
                 review_notes = 'Closed automatically: invoice was voided'
             WHERE sale_id = ?3 AND status = 'pending'",
            params![admin.display_name, now, sale.id],
        )?;

        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "SALE_VOID",
            "sale",
            &sale.invoice_no,
            &format!("Voided invoice {} (reversed=Rs.{}, reason={})", sale.invoice_no, rs(total_reversed_cash), reason),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_sale_by_id(&conn, sale.id)
    }

    pub fn partial_return_sale(
        &self,
        token: &str,
        req: PartialReturnRequest,
    ) -> PosResult<SaleReturnRecord> {
        let admin = self.verify_admin_refund_password(
            token,
            req.password.as_deref(),
            "process a return",
        )?;
        if req.items.is_empty() {
            return Err(PosError::Validation(
                "Select at least one item and quantity to return".into(),
            ));
        }
        let mut conn = self.lock();
        let sale = Self::fetch_sale_by_id(&conn, req.sale_id)?;
        if sale.status == "refunded" {
            return Err(PosError::Conflict("Invoice is already fully refunded".into()));
        }
        if sale.status == "voided" {
            return Err(PosError::Conflict("Invoice is voided and cannot be returned".into()));
        }
        let today = Self::today_str();
        Self::ensure_day_open(&conn, &today)?;

        let chosen_method = match req
            .refund_method
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        {
            Some(m) => {
                if !matches!(m.as_str(), "cash" | "upi" | "card" | "bank") {
                    return Err(PosError::Validation(
                        "Invalid refund payout method (use cash, upi, card, or bank)".into(),
                    ));
                }
                m
            }
            None => {
                if matches!(sale.payment_method.as_str(), "cash" | "upi" | "card" | "bank") {
                    sale.payment_method.clone()
                } else {
                    "cash".to_string()
                }
            }
        };

        let mut item_map: HashMap<i64, &SaleItemRecord> = HashMap::new();
        for it in &sale.items {
            item_map.insert(it.id, it);
        }
        let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
        let mut validated: Vec<(&SaleItemRecord, f64, bool)> = Vec::new();
        for inp in &req.items {
            if !inp.qty.is_finite() || inp.qty <= 0.0 {
                return Err(PosError::Validation("Return quantity must be greater than zero".into()));
            }
            if !seen.insert(inp.sale_item_id) {
                return Err(PosError::Validation("Duplicate item in return request".into()));
            }
            let Some(item) = item_map.get(&inp.sale_item_id).copied() else {
                return Err(PosError::NotFound(format!(
                    "Sale item ID {} does not belong to invoice {}",
                    inp.sale_item_id, sale.invoice_no
                )));
            };
            let ret_qty = (inp.qty * 1000.0).round() / 1000.0;
            let unreturned = ((item.qty - item.returned_qty) * 1000.0).round() / 1000.0;
            if ret_qty > unreturned + 1e-6 {
                return Err(PosError::Validation(format!(
                    "Cannot return {} of '{}' (only {} remaining)",
                    ret_qty, item.name, unreturned
                )));
            }
            let takes_all_remaining = (ret_qty - unreturned).abs() <= 1e-6;
            validated.push((item, ret_qty.min(unreturned), takes_all_remaining));
        }

        struct ReturnLineEntry {
            si_id: i64,
            pid: Option<i64>,
            sku: String,
            name: String,
            rqty: f64,
            rtaxable: i64,
            rcgst: i64,
            rsgst: i64,
            rigst: i64,
            rtotal: i64,
        }
        let tx = conn.unchecked_transaction()?;
        let mut line_entries: Vec<ReturnLineEntry> = Vec::with_capacity(validated.len());
        let mut total_reversal = 0i64;
        let mut total_tax_reversal = 0i64;

        for (item, ret_qty, takes_all) in &validated {
            let (rtaxable, rcgst, rsgst, rigst, rtotal) = if *takes_all && item.returned_qty <= 1e-6 {
                (item.taxable_paise, item.cgst_paise, item.sgst_paise, item.igst_paise, item.total_paise)
            } else if *takes_all {
                let prev_sums: (i64, i64, i64, i64, i64) = tx.query_row(
                    "SELECT COALESCE(SUM(taxable_paise),0), COALESCE(SUM(cgst_paise),0),
                            COALESCE(SUM(sgst_paise),0), COALESCE(SUM(igst_paise),0),
                            COALESCE(SUM(total_paise),0)
                     FROM sale_return_items WHERE sale_item_id = ?1",
                    params![item.id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )?;
                (
                    (item.taxable_paise - prev_sums.0).max(0),
                    (item.cgst_paise - prev_sums.1).max(0),
                    (item.sgst_paise - prev_sums.2).max(0),
                    (item.igst_paise - prev_sums.3).max(0),
                    (item.total_paise - prev_sums.4).max(0),
                )
            } else {
                (
                    Self::prop_paise(item.taxable_paise, *ret_qty, item.qty),
                    Self::prop_paise(item.cgst_paise, *ret_qty, item.qty),
                    Self::prop_paise(item.sgst_paise, *ret_qty, item.qty),
                    Self::prop_paise(item.igst_paise, *ret_qty, item.qty),
                    Self::prop_paise(item.total_paise, *ret_qty, item.qty),
                )
            };
            total_reversal = total_reversal.saturating_add(rtotal);
            total_tax_reversal = total_tax_reversal
                .saturating_add(rcgst)
                .saturating_add(rsgst)
                .saturating_add(rigst);
            line_entries.push(ReturnLineEntry {
                si_id: item.id,
                pid: item.product_id,
                sku: item.sku.clone(),
                name: item.name.clone(),
                rqty: *ret_qty,
                rtaxable,
                rcgst,
                rsgst,
                rigst,
                rtotal,
            });
        }

        // Check if returning these items completes a full return of the entire invoice
        let mut all_returned = true;
        let ret_by_item: HashMap<i64, f64> = line_entries
            .iter()
            .map(|e| (e.si_id, e.rqty))
            .collect();
        for it in &sale.items {
            let new_ret = it.returned_qty + ret_by_item.get(&it.id).copied().unwrap_or(0.0);
            if new_ret + 1e-6 < it.qty {
                all_returned = false;
                break;
            }
        }

        if all_returned {
            let prev_returned_val: i64 = tx.query_row(
                "SELECT COALESCE(SUM(refund_tax_reversal_paise), 0) FROM sale_returns WHERE sale_id = ?1",
                params![sale.id],
                |r| r.get(0),
            )?;
            let prev_returned_tax: i64 = tx.query_row(
                "SELECT COALESCE(SUM(refund_tax_paise), 0) FROM sale_returns WHERE sale_id = ?1",
                params![sale.id],
                |r| r.get(0),
            )?;
            total_reversal = (sale.grand_total_paise - prev_returned_val).max(0);
            total_tax_reversal = (sale.total_tax_paise - prev_returned_tax).max(0);
        }

        // Reduce unpaid balance first, then refund actual cash collected (never exceed paid - already_refunded).
        let receivable_reduction = total_reversal.min(sale.balance_due_paise);
        let available_cash_refund = (sale.paid_amount_paise - sale.refunded_cash_paise).max(0);
        let cash_refund_paise = (total_reversal - receivable_reduction).min(available_cash_refund).max(0);
        let new_balance_due = if all_returned {
            0
        } else {
            (sale.balance_due_paise - receivable_reduction).max(0)
        };

        let return_no = Self::next_credit_note_no(&tx)?;
        let kind_str = if all_returned { "full" } else { "partial" };
        let now = Self::now_str();
        let reason = req.reason.trim().to_string();

        tx.execute(
            "INSERT INTO credit_notes (credit_note_no, sale_id, invoice_no, refund_amount_paise, refund_tax_paise, refund_method, reason, refunded_by, refunded_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                return_no,
                sale.id,
                sale.invoice_no,
                total_reversal,
                total_tax_reversal,
                chosen_method,
                reason,
                admin.display_name,
                now
            ],
        )?;
        tx.execute(
            "INSERT INTO sale_returns (return_no, sale_id, invoice_no, kind, refund_tax_reversal_paise, refund_tax_paise, cash_refund_paise, refund_method, reason, refunded_by, refunded_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                return_no,
                sale.id,
                sale.invoice_no,
                kind_str,
                total_reversal,
                total_tax_reversal,
                cash_refund_paise,
                chosen_method,
                reason,
                admin.display_name,
                now
            ],
        )?;
        let ret_id = tx.last_insert_rowid();

        let mut out_items: Vec<SaleReturnItemRecord> = Vec::with_capacity(line_entries.len());
        for ReturnLineEntry { si_id, pid, sku, name, rqty, rtaxable, rcgst, rsgst, rigst, rtotal } in line_entries {
            tx.execute(
                "UPDATE sale_items SET returned_qty = ROUND(returned_qty + ?1, 3) WHERE id = ?2",
                params![rqty, si_id],
            )?;
            tx.execute(
                "INSERT INTO sale_return_items (return_id, sale_item_id, product_id, sku, name, qty, taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![ret_id, si_id, pid, sku, name, rqty, rtaxable, rcgst, rsgst, rigst, rtotal],
            )?;
            let sri_id = tx.last_insert_rowid();
            if let Some(product_id) = pid {
                tx.execute(
                    "UPDATE products SET stock_qty = ROUND(stock_qty + ?1, 3), updated_at = ?2 WHERE id = ?3",
                    params![rqty, now, product_id],
                )?;
                tx.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Partial Return', ?3, ?4, ?5)",
                    params![product_id, rqty, return_no, admin.display_name, now],
                )?;
            }
            out_items.push(SaleReturnItemRecord {
                id: sri_id,
                sale_item_id: si_id,
                product_id: pid,
                sku,
                name,
                qty: rqty,
                taxable_paise: rtaxable,
                cgst_paise: rcgst,
                sgst_paise: rsgst,
                igst_paise: rigst,
                total_paise: rtotal,
            });
        }

        if cash_refund_paise > 0 {
            tx.execute(
                "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, kind, paid_at, notes, created_by, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'refund', ?5, ?6, ?7, ?8)",
                params![
                    sale.id,
                    sale.customer_id,
                    cash_refund_paise,
                    chosen_method,
                    today,
                    format!("Return {}", return_no),
                    admin.display_name,
                    now
                ],
            )?;
        }

        let note_tag = if reason.is_empty() {
            format!("[{} return {} by {}]", kind_str, return_no, admin.display_name)
        } else {
            format!("[{} return {} by {}: {}]", kind_str, return_no, admin.display_name, reason)
        };
        let new_notes = format!("{} {}", sale.notes.trim(), note_tag).trim().to_string();
        if all_returned {
            tx.execute(
                "UPDATE sales SET
                    status = 'refunded',
                    payment_status = 'refunded',
                    balance_due_paise = 0,
                    refunded_cash_paise = refunded_cash_paise + ?1,
                    credit_note_no = ?2,
                    refunded_at = ?3,
                    refunded_by = ?4,
                    refund_method = ?5,
                    notes = ?6
                 WHERE id = ?7",
                params![
                    cash_refund_paise,
                    return_no,
                    now,
                    admin.display_name,
                    chosen_method,
                    new_notes,
                    sale.id
                ],
            )?;
        } else {
            let new_pay_status = if new_balance_due == 0 {
                "paid"
            } else if sale.paid_amount_paise > sale.refunded_cash_paise + cash_refund_paise {
                "partial"
            } else {
                "unpaid"
            };
            tx.execute(
                "UPDATE sales SET
                    balance_due_paise = ?1,
                    payment_status = ?2,
                    refunded_cash_paise = refunded_cash_paise + ?3,
                    notes = ?4
                 WHERE id = ?5",
                params![new_balance_due, new_pay_status, cash_refund_paise, new_notes, sale.id],
            )?;
        }

        if let Some(cid) = sale.customer_id {
            tx.execute(
                "UPDATE customers SET total_spent_paise = MAX(0, total_spent_paise - ?1) WHERE id = ?2",
                params![total_reversal, cid],
            )?;
        }

        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            if all_returned { "SALE_REFUND" } else { "SALE_PARTIAL_RETURN" },
            "sale",
            &sale.invoice_no,
            &format!(
                "Return {} ({}) on {} reversal=Rs.{} cash_refund=Rs.{} method={}",
                return_no,
                kind_str,
                sale.invoice_no,
                rs(total_reversal),
                rs(cash_refund_paise),
                chosen_method
            ),
        );

        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(SaleReturnRecord {
            id: ret_id,
            return_no,
            sale_id: sale.id,
            invoice_no: sale.invoice_no,
            kind: kind_str.to_string(),
            refund_tax_reversal_paise: total_reversal,
            refund_tax_paise: total_tax_reversal,
            cash_refund_paise,
            refund_method: chosen_method,
            reason,
            refunded_by: admin.display_name,
            refunded_at: now,
            items: out_items,
        })
    }

    pub fn list_sale_returns(
        &self,
        token: &str,
        sale_id_opt: Option<i64>,
    ) -> PosResult<Vec<SaleReturnRecord>> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        if let Some(sid) = sale_id_opt {
            let sale = Self::fetch_sale_by_id(&conn, sid)?;
            if !user.role.is_admin_or_above() && sale.customer_id.is_none() {
                Self::ensure_sale_access(&user, &sale, "view")?;
            }
        } else if !user.role.is_admin_or_above() {
            return Err(PosError::Forbidden("Administrator access required".into()));
        }

        let (sql, args): (&str, Vec<i64>) = if let Some(sid) = sale_id_opt {
            (
                "SELECT id, return_no, sale_id, invoice_no, kind, refund_tax_reversal_paise,
                        refund_tax_paise, cash_refund_paise, refund_method, reason, refunded_by, refunded_at
                 FROM sale_returns WHERE sale_id = ?1 ORDER BY id DESC",
                vec![sid],
            )
        } else {
            (
                "SELECT id, return_no, sale_id, invoice_no, kind, refund_tax_reversal_paise,
                        refund_tax_paise, cash_refund_paise, refund_method, reason, refunded_by, refunded_at
                 FROM sale_returns ORDER BY id DESC LIMIT 200",
                vec![],
            )
        };
        let mut stmt = conn.prepare(sql)?;
        let mut returns = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                Ok(SaleReturnRecord {
                    id: r.get(0)?,
                    return_no: r.get(1)?,
                    sale_id: r.get(2)?,
                    invoice_no: r.get(3)?,
                    kind: r.get(4)?,
                    refund_tax_reversal_paise: r.get(5)?,
                    refund_tax_paise: r.get(6)?,
                    cash_refund_paise: r.get(7)?,
                    refund_method: r.get(8)?,
                    reason: r.get(9)?,
                    refunded_by: r.get(10)?,
                    refunded_at: r.get(11)?,
                    items: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut item_stmt = conn.prepare(
            "SELECT id, sale_item_id, product_id, sku, name, qty,
                    taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise
             FROM sale_return_items WHERE return_id = ?1 ORDER BY id ASC",
        )?;
        for ret in &mut returns {
            ret.items = item_stmt
                .query_map(params![ret.id], |r| {
                    Ok(SaleReturnItemRecord {
                        id: r.get(0)?,
                        sale_item_id: r.get(1)?,
                        product_id: r.get(2)?,
                        sku: r.get(3)?,
                        name: r.get(4)?,
                        qty: r.get(5)?,
                        taxable_paise: r.get(6)?,
                        cgst_paise: r.get(7)?,
                        sgst_paise: r.get(8)?,
                        igst_paise: r.get(9)?,
                        total_paise: r.get(10)?,
                    })
                })?
                .collect::<Result<Vec<_>, _>>()?;
        }
        Ok(returns)
    }

    // Staff Refund Requests Workflow
    fn row_to_refund_request(r: &rusqlite::Row<'_>) -> rusqlite::Result<RefundRequestRecord> {
        let items_json: String = r.get(4)?;
        let items: Vec<PartialReturnLineInput> = serde_json::from_str(&items_json).unwrap_or_default();
        Ok(RefundRequestRecord {
            id: r.get(0)?,
            sale_id: r.get(1)?,
            invoice_no: r.get(2)?,
            kind: r.get(3)?,
            items,
            refund_method: r.get(5)?,
            reason: r.get(6)?,
            requested_by_id: r.get(7)?,
            requested_by: r.get(8)?,
            requested_at: r.get(9)?,
            status: r.get(10)?,
            reviewed_by: r.get(11)?,
            reviewed_at: r.get(12)?,
            review_notes: r.get(13)?,
            return_no: r.get(14)?,
        })
    }

    pub fn create_refund_request(
        &self,
        token: &str,
        req: CreateRefundRequestPayload,
    ) -> PosResult<RefundRequestRecord> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let sale = Self::fetch_sale_by_id(&conn, req.sale_id)?;
        if !user.role.is_admin_or_above() && sale.cashier_id != Some(user.id) && sale.customer_id.is_none() {
            return Err(PosError::Forbidden(
                "You can only request a refund for your own bills or customer-linked bills".into(),
            ));
        }
        if sale.status == "refunded" {
            return Err(PosError::Conflict("This invoice is already refunded".into()));
        }
        if sale.status == "voided" {
            return Err(PosError::Conflict("This invoice is already voided".into()));
        }
        let dup_pending: i64 = conn.query_row(
            "SELECT COUNT(*) FROM refund_requests WHERE sale_id = ?1 AND status = 'pending'",
            params![sale.id],
            |r| r.get(0),
        )?;
        if dup_pending > 0 {
            return Err(PosError::Conflict(format!(
                "A pending refund request already exists for invoice {}",
                sale.invoice_no
            )));
        }

        let kind = match req.kind.trim().to_ascii_lowercase().as_str() {
            "partial" => "partial",
            _ => "full",
        };
        let mut clean_items: Vec<PartialReturnLineInput> = Vec::new();
        if kind == "partial" {
            if req.items.is_empty() {
                return Err(PosError::Validation(
                    "Select at least one item to request a partial refund".into(),
                ));
            }
            let item_map: HashMap<i64, &SaleItemRecord> =
                sale.items.iter().map(|it| (it.id, it)).collect();
            let mut seen = std::collections::HashSet::new();
            for inp in &req.items {
                if !inp.qty.is_finite() || inp.qty <= 0.0 {
                    return Err(PosError::Validation("Return quantity must be greater than zero".into()));
                }
                if !seen.insert(inp.sale_item_id) {
                    return Err(PosError::Validation("Duplicate item in refund request".into()));
                }
                let Some(it) = item_map.get(&inp.sale_item_id) else {
                    return Err(PosError::NotFound("Selected bill item not found".into()));
                };
                let unreturned = ((it.qty - it.returned_qty) * 1000.0).round() / 1000.0;
                if inp.qty > unreturned + 1e-6 {
                    return Err(PosError::Validation(format!(
                        "Requested qty ({}) exceeds remaining qty ({}) for '{}'",
                        inp.qty, unreturned, it.name
                    )));
                }
                clean_items.push(PartialReturnLineInput {
                    sale_item_id: inp.sale_item_id,
                    qty: (inp.qty * 1000.0).round() / 1000.0,
                });
            }
        }

        let refund_method = match req
            .refund_method
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        {
            Some(m) => {
                if !matches!(m.as_str(), "cash" | "upi" | "card" | "bank") {
                    return Err(PosError::Validation(
                        "Invalid refund payout method (use cash, upi, card, or bank)".into(),
                    ));
                }
                m
            }
            None => String::new(),
        };
        let reason: String = req.reason.trim().chars().take(500).collect();
        if reason.is_empty() {
            return Err(PosError::Validation(
                "Please provide a reason for the refund request".into(),
            ));
        }

        let items_json = serde_json::to_string(&clean_items)?;
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO refund_requests (
                sale_id, invoice_no, kind, items_json, refund_method, reason,
                requested_by_id, requested_by, requested_at, status, review_notes
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'pending', '')",
            params![
                sale.id,
                sale.invoice_no,
                kind,
                items_json,
                refund_method,
                reason,
                user.id,
                user.display_name,
                now
            ],
        )?;
        let id = tx.last_insert_rowid();
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "REFUND_REQ_CREATE",
            "refund_request",
            &sale.invoice_no,
            &format!("Requested {} refund for {} (reason={})", kind, sale.invoice_no, reason),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT id, sale_id, invoice_no, kind, items_json, refund_method, reason,
                    requested_by_id, requested_by, requested_at, status,
                    reviewed_by, reviewed_at, review_notes, return_no
             FROM refund_requests WHERE id = ?1",
            params![id],
            Self::row_to_refund_request,
        )
        .map_err(Into::into)
    }

    pub fn list_refund_requests(
        &self,
        token: &str,
        status_filter: Option<&str>,
    ) -> PosResult<Vec<RefundRequestRecord>> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let mut sql = String::from(
            "SELECT id, sale_id, invoice_no, kind, items_json, refund_method, reason,
                    requested_by_id, requested_by, requested_at, status,
                    reviewed_by, reviewed_at, review_notes, return_no
             FROM refund_requests WHERE 1=1",
        );
        let mut args: Vec<String> = Vec::new();
        if !user.role.is_admin_or_above() {
            sql.push_str(" AND requested_by_id = ?");
            args.push(user.id.to_string());
        }
        if let Some(st) = status_filter
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| matches!(s.as_str(), "pending" | "approved" | "rejected"))
        {
            sql.push_str(" AND status = ?");
            args.push(st);
        }
        sql.push_str(" ORDER BY CASE WHEN status = 'pending' THEN 0 ELSE 1 END, id DESC LIMIT 300");
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), Self::row_to_refund_request)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn review_refund_request(
        &self,
        token: &str,
        req: ReviewRefundRequestPayload,
    ) -> PosResult<RefundRequestRecord> {
        let _reviewing = self.refund_review.lock().unwrap_or_else(|e| e.into_inner());
        let req_row = {
            let conn = self.lock();
            let _admin = Self::require_admin(&conn, token)?;
            conn.query_row(
                "SELECT id, sale_id, invoice_no, kind, items_json, refund_method, reason,
                        requested_by_id, requested_by, requested_at, status,
                        reviewed_by, reviewed_at, review_notes, return_no
                 FROM refund_requests WHERE id = ?1",
                params![req.id],
                Self::row_to_refund_request,
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Refund request not found".into()))?
        };
        if req_row.status != "pending" {
            return Err(PosError::Conflict(format!(
                "Refund request #{} was already {}",
                req_row.id, req_row.status
            )));
        }

        let review_notes: String = req.review_notes.trim().chars().take(400).collect();
        if !req.approve {
            let mut conn = self.lock();
            let admin = Self::require_admin(&conn, token)?;
            let now = Self::now_str();
            let tx = conn.unchecked_transaction()?;
            let updated = tx.execute(
                "UPDATE refund_requests
                 SET status = 'rejected', reviewed_by = ?1, reviewed_at = ?2, review_notes = ?3
                 WHERE id = ?4 AND status = 'pending'",
                params![admin.display_name, now, review_notes, req_row.id],
            )?;
            if updated == 0 {
                return Err(PosError::Conflict("Refund request was already reviewed".into()));
            }
            Self::log_activity(
                &tx,
                Some(admin.id),
                &admin.username,
                admin.role.as_str(),
                "REFUND_REQ_REJECT",
                "refund_request",
                &req_row.invoice_no,
                &format!("Rejected refund request #{} for {} ({})", req_row.id, req_row.invoice_no, review_notes),
            );
            tx.commit()?;
            self.persist_or_reload(&mut conn)?;
            return conn
                .query_row(
                    "SELECT id, sale_id, invoice_no, kind, items_json, refund_method, reason,
                            requested_by_id, requested_by, requested_at, status,
                            reviewed_by, reviewed_at, review_notes, return_no
                     FROM refund_requests WHERE id = ?1",
                    params![req_row.id],
                    Self::row_to_refund_request,
                )
                .map_err(Into::into);
        }

        // Approve: execute full refund or partial return with chosen payout method & admin password check
        let chosen_method = req
            .refund_method
            .as_deref()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                if req_row.refund_method.trim().is_empty() {
                    None
                } else {
                    Some(req_row.refund_method.trim())
                }
            })
            .map(|s| s.to_string());
        let return_no_opt = if req_row.kind == "partial" && !req_row.items.is_empty() {
            let ret = self.partial_return_sale(
                token,
                PartialReturnRequest {
                    sale_id: req_row.sale_id,
                    items: req_row.items.clone(),
                    refund_method: chosen_method,
                    reason: format!("{} [Staff req by {}]", req_row.reason, req_row.requested_by),
                    password: req.password,
                },
            )?;
            Some(ret.return_no)
        } else {
            let sale = self.refund_sale_with_method(
                token,
                req_row.sale_id,
                &format!("{} [Staff req by {}]", req_row.reason, req_row.requested_by),
                req.password.as_deref(),
                chosen_method.as_deref(),
            )?;
            sale.credit_note_no
        };

        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE refund_requests
             SET status = 'approved', reviewed_by = ?1, reviewed_at = ?2,
                 review_notes = ?3, return_no = ?4
             WHERE id = ?5",
            params![admin.display_name, now, review_notes, return_no_opt, req_row.id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "REFUND_REQ_APPROVE",
            "refund_request",
            &req_row.invoice_no,
            &format!(
                "Approved refund request #{} for {} (return_no={})",
                req_row.id,
                req_row.invoice_no,
                return_no_opt.as_deref().unwrap_or("")
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT id, sale_id, invoice_no, kind, items_json, refund_method, reason,
                    requested_by_id, requested_by, requested_at, status,
                    reviewed_by, reviewed_at, review_notes, return_no
             FROM refund_requests WHERE id = ?1",
            params![req_row.id],
            Self::row_to_refund_request,
        )
        .map_err(Into::into)
    }

    // Shifts (Cash Drawer Float, Pay-In / Drop, X-Report)
    fn hydrate_shift(conn: &Connection, mut shift: ShiftRecord) -> PosResult<ShiftRecord> {
        let mut m_stmt = conn.prepare(
            "SELECT id, shift_id, kind, amount_paise, reason, created_by, created_at
             FROM shift_cash_movements WHERE shift_id = ?1 ORDER BY id ASC",
        )?;
        let movements = m_stmt
            .query_map(params![shift.id], |r| {
                Ok(ShiftCashMovement {
                    id: r.get(0)?,
                    shift_id: r.get(1)?,
                    kind: r.get(2)?,
                    amount_paise: r.get(3)?,
                    reason: r.get(4)?,
                    created_by: r.get(5)?,
                    created_at: r.get(6)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut cash_in = 0i64;
        let mut cash_out = 0i64;
        for m in &movements {
            if m.kind == "pay_in" {
                cash_in = cash_in.saturating_add(m.amount_paise);
            } else {
                cash_out = cash_out.saturating_add(m.amount_paise);
            }
        }
        let end_ts = shift.closed_at.clone().unwrap_or_else(|| "9999-12-31 23:59:59".to_string());
        // Money entered now but dated another day was never in this drawer.
        let (cash_sales, cash_refunds): (i64, i64) = conn.query_row(
            "SELECT
                COALESCE(SUM(CASE WHEN COALESCE(kind,'payment')='payment' THEN amount_paise ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN COALESCE(kind,'payment')='refund'  THEN amount_paise ELSE 0 END), 0)
             FROM (SELECT payment_method, kind, amount_paise, paid_at, voided_at, created_at FROM sale_payments
                   UNION ALL
                   SELECT payment_method, 'payment', amount_paise, paid_at, voided_at, created_at FROM customer_payments)
             WHERE payment_method = 'cash'
               AND COALESCE(voided_at, '') = ''
               AND created_at >= ?1 AND created_at <= ?2
               AND SUBSTR(paid_at, 1, 10) = SUBSTR(created_at, 1, 10)",
            params![shift.opened_at, end_ts],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let cash_paid_out: i64 = conn.query_row(
            "SELECT COALESCE(SUM(amount_paise), 0)
             FROM (SELECT payment_method, amount_paise, paid_at, voided_at, created_at FROM expense_payments
                   UNION ALL
                   SELECT payment_method, amount_paise, paid_at, voided_at, created_at FROM stock_purchase_payments
                   UNION ALL
                   SELECT payment_method, amount_paise, paid_at, voided_at, created_at FROM supplier_payments
                   WHERE COALESCE(is_historical, 0) = 0)
             WHERE payment_method = 'cash'
               AND COALESCE(voided_at, '') = ''
               AND created_at >= ?1 AND created_at <= ?2
               AND SUBSTR(paid_at, 1, 10) = SUBSTR(created_at, 1, 10)",
            params![shift.opened_at, end_ts],
            |r| r.get(0),
        )?;
        shift.cash_in_paise = cash_in;
        shift.cash_out_paise = cash_out.saturating_add(cash_paid_out);
        shift.cash_sales_paise = cash_sales;
        shift.cash_refunds_paise = cash_refunds;
        if shift.status == "open" {
            shift.expected_cash_paise = shift
                .opening_float_paise
                .saturating_add(cash_sales)
                .saturating_sub(cash_refunds)
                .saturating_add(cash_in)
                .saturating_sub(shift.cash_out_paise);
        }
        shift.movements = movements;
        Ok(shift)
    }

    fn row_to_shift_base(r: &rusqlite::Row<'_>) -> rusqlite::Result<ShiftRecord> {
        Ok(ShiftRecord {
            id: r.get(0)?,
            user_id: r.get(1)?,
            username: r.get(2)?,
            display_name: r.get(3)?,
            opening_float_paise: r.get(4)?,
            expected_cash_paise: r.get(5)?,
            counted_cash_paise: r.get(6)?,
            variance_paise: r.get(7)?,
            cash_in_paise: r.get(8)?,
            cash_out_paise: r.get(9)?,
            status: r.get(10)?,
            notes: r.get(11)?,
            opened_at: r.get(12)?,
            closed_at: r.get(13)?,
            closed_by: r.get(14)?,
            cash_sales_paise: 0,
            cash_refunds_paise: 0,
            movements: Vec::new(),
        })
    }

    pub fn open_shift(&self, token: &str, req: OpenShiftRequest) -> PosResult<ShiftRecord> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        Self::check_amount(req.opening_float_paise, "Opening cash")?;
        if req.opening_float_paise < 0 {
            return Err(PosError::Validation(
                "Opening cash float cannot be negative".into(),
            ));
        }
        let already: i64 = conn.query_row(
            "SELECT COUNT(*) FROM shifts WHERE user_id = ?1 AND status = 'open'",
            params![user.id],
            |r| r.get(0),
        )?;
        if already > 0 {
            return Err(PosError::Conflict(
                "You already have an open shift. Close it before opening a new one.".into(),
            ));
        }
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO shifts (user_id, username, display_name, opening_float_paise, expected_cash_paise, status, notes, opened_at)
             VALUES (?1, ?2, ?3, ?4, ?4, 'open', ?5, ?6)",
            params![user.id, user.username, user.display_name, req.opening_float_paise, req.notes.trim(), now],
        )?;
        let id = tx.last_insert_rowid();
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "SHIFT_OPEN",
            "shift",
            &id.to_string(),
            &format!("Opened shift #{} with float Rs.{}", id, rs(req.opening_float_paise)),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        let base = conn.query_row(
            "SELECT id, user_id, username, display_name, opening_float_paise, expected_cash_paise,
                    counted_cash_paise, variance_paise, cash_in_paise, cash_out_paise,
                    status, notes, opened_at, closed_at, closed_by
             FROM shifts WHERE id = ?1",
            params![id],
            Self::row_to_shift_base,
        )?;
        Self::hydrate_shift(&conn, base)
    }

    pub fn get_active_shift(&self, token: &str) -> PosResult<Option<ShiftRecord>> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let base = conn
            .query_row(
                "SELECT id, user_id, username, display_name, opening_float_paise, expected_cash_paise,
                        counted_cash_paise, variance_paise, cash_in_paise, cash_out_paise,
                        status, notes, opened_at, closed_at, closed_by
                 FROM shifts WHERE user_id = ?1 AND status = 'open'
                 ORDER BY id DESC LIMIT 1",
                params![user.id],
                Self::row_to_shift_base,
            )
            .optional()?;
        match base {
            Some(s) => Ok(Some(Self::hydrate_shift(&conn, s)?)),
            None => Ok(None),
        }
    }

    pub fn record_shift_cash_movement(
        &self,
        token: &str,
        req: ShiftCashMovementRequest,
    ) -> PosResult<ShiftRecord> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let kind = req.kind.trim().to_ascii_lowercase();
        if !matches!(kind.as_str(), "pay_in" | "drop") {
            return Err(PosError::Validation(
                "Movement kind must be 'pay_in' or 'drop'".into(),
            ));
        }
        Self::check_amount(req.amount_paise, "Amount")?;
        if req.amount_paise <= 0 {
            return Err(PosError::Validation(
                "Amount must be greater than zero".into(),
            ));
        }
        let shift_id: i64 = conn
            .query_row(
                "SELECT id FROM shifts WHERE user_id = ?1 AND status = 'open' ORDER BY id DESC LIMIT 1",
                params![user.id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("No open shift found. Open a shift first.".into()))?;
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO shift_cash_movements (shift_id, kind, amount_paise, reason, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![shift_id, kind, req.amount_paise, req.reason.trim(), user.display_name, now],
        )?;
        if kind == "pay_in" {
            tx.execute(
                "UPDATE shifts SET cash_in_paise = cash_in_paise + ?1 WHERE id = ?2",
                params![req.amount_paise, shift_id],
            )?;
        } else {
            tx.execute(
                "UPDATE shifts SET cash_out_paise = cash_out_paise + ?1 WHERE id = ?2",
                params![req.amount_paise, shift_id],
            )?;
        }
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "SHIFT_CASH_MOVE",
            "shift",
            &shift_id.to_string(),
            &format!("Shift #{} {} Rs.{} ({})", shift_id, kind, rs(req.amount_paise), req.reason.trim()),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        let base = conn.query_row(
            "SELECT id, user_id, username, display_name, opening_float_paise, expected_cash_paise,
                    counted_cash_paise, variance_paise, cash_in_paise, cash_out_paise,
                    status, notes, opened_at, closed_at, closed_by
             FROM shifts WHERE id = ?1",
            params![shift_id],
            Self::row_to_shift_base,
        )?;
        Self::hydrate_shift(&conn, base)
    }

    pub fn close_shift(&self, token: &str, req: CloseShiftRequest) -> PosResult<ShiftRecord> {
        let mut conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        Self::check_amount(req.counted_cash_paise, "Counted cash")?;
        if req.counted_cash_paise < 0 {
            return Err(PosError::Validation(
                "Counted cash cannot be negative".into(),
            ));
        }
        let base = conn
            .query_row(
                "SELECT id, user_id, username, display_name, opening_float_paise, expected_cash_paise,
                        counted_cash_paise, variance_paise, cash_in_paise, cash_out_paise,
                        status, notes, opened_at, closed_at, closed_by
                 FROM shifts WHERE user_id = ?1 AND status = 'open'
                 ORDER BY id DESC LIMIT 1",
                params![user.id],
                Self::row_to_shift_base,
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("No open shift found".into()))?;
        let hydrated = Self::hydrate_shift(&conn, base)?;
        let expected = hydrated.expected_cash_paise;
        let variance = req.counted_cash_paise.saturating_sub(expected);
        let now = Self::now_str();
        let merged_notes = if req.notes.trim().is_empty() {
            hydrated.notes.clone()
        } else if hydrated.notes.trim().is_empty() {
            req.notes.trim().to_string()
        } else {
            format!("{} | {}", hydrated.notes.trim(), req.notes.trim())
        };
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE shifts SET
                expected_cash_paise = ?1,
                counted_cash_paise = ?2,
                variance_paise = ?3,
                cash_in_paise = ?4,
                cash_out_paise = ?5,
                status = 'closed',
                notes = ?6,
                closed_at = ?7,
                closed_by = ?8
             WHERE id = ?9",
            params![
                expected,
                req.counted_cash_paise,
                variance,
                hydrated.cash_in_paise,
                hydrated.cash_out_paise,
                merged_notes,
                now,
                user.display_name,
                hydrated.id
            ],
        )?;
        Self::log_activity(
            &tx,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            "SHIFT_CLOSE",
            "shift",
            &hydrated.id.to_string(),
            &format!(
                "Closed shift #{} expected=Rs.{} counted=Rs.{} variance=Rs.{}",
                hydrated.id,
                rs(expected),
                rs(req.counted_cash_paise),
                rs(variance)
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        let closed_base = conn.query_row(
            "SELECT id, user_id, username, display_name, opening_float_paise, expected_cash_paise,
                    counted_cash_paise, variance_paise, cash_in_paise, cash_out_paise,
                    status, notes, opened_at, closed_at, closed_by
             FROM shifts WHERE id = ?1",
            params![hydrated.id],
            Self::row_to_shift_base,
        )?;
        Self::hydrate_shift(&conn, closed_base)
    }

    pub fn list_shifts(&self, token: &str, limit: i64) -> PosResult<Vec<ShiftRecord>> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let lim = limit.clamp(1, 5000);
        let bases: Vec<ShiftRecord> = if user.role.is_admin_or_above() {
            let mut stmt = conn.prepare(
                "SELECT id, user_id, username, display_name, opening_float_paise, expected_cash_paise,
                        counted_cash_paise, variance_paise, cash_in_paise, cash_out_paise,
                        status, notes, opened_at, closed_at, closed_by
                 FROM shifts ORDER BY id DESC LIMIT ?1",
            )?;
            let r = stmt
                .query_map(params![lim], Self::row_to_shift_base)?
                .collect::<Result<Vec<_>, _>>()?;
            r
        } else {
            let mut stmt = conn.prepare(
                "SELECT id, user_id, username, display_name, opening_float_paise, expected_cash_paise,
                        counted_cash_paise, variance_paise, cash_in_paise, cash_out_paise,
                        status, notes, opened_at, closed_at, closed_by
                 FROM shifts WHERE user_id = ?1 ORDER BY id DESC LIMIT ?2",
            )?;
            let r = stmt
                .query_map(params![user.id, lim], Self::row_to_shift_base)?
                .collect::<Result<Vec<_>, _>>()?;
            r
        };
        let mut out = Vec::with_capacity(bases.len());
        for s in bases {
            out.push(Self::hydrate_shift(&conn, s)?);
        }
        Ok(out)
    }

    // Day-End Close (Z-Report)
    /// One row per item sold (`sign` 1, on the bill's date) and per item returned (`sign` -1, on the
    /// credit note's date). A refund therefore never rewrites the day or month the goods were sold in.
    const SOLD_AND_RETURNED: &'static str = "(
        SELECT s.created_at AS at, 1 AS sign, si.sku, si.name, si.hsn_code, si.gst_rate_bps, si.qty,
               si.taxable_paise, si.cgst_paise, si.sgst_paise, si.igst_paise, si.total_paise
        FROM sales s JOIN sale_items si ON si.sale_id = s.id
        WHERE s.status IN ('completed', 'refunded')
        UNION ALL
        SELECT sr.refunded_at, -1, si.sku, si.name, si.hsn_code, si.gst_rate_bps, ri.qty,
               ri.taxable_paise, ri.cgst_paise, ri.sgst_paise, ri.igst_paise, ri.total_paise
        FROM sale_returns sr
        JOIN sale_return_items ri ON ri.return_id = sr.id
        JOIN sale_items si ON si.id = ri.sale_item_id
        UNION ALL
        -- Refunds made by app versions that did not keep return records.
        SELECT COALESCE(s.refunded_at, s.created_at), -1, si.sku, si.name, si.hsn_code, si.gst_rate_bps, si.qty,
               si.taxable_paise, si.cgst_paise, si.sgst_paise, si.igst_paise, si.total_paise
        FROM sales s JOIN sale_items si ON si.sale_id = s.id
        WHERE s.status = 'refunded' AND NOT EXISTS (SELECT 1 FROM sale_returns sr WHERE sr.sale_id = s.id))";

    /// Value of credit notes given from `from_ts` up to (not including) `to_ts`.
    fn returned_value(conn: &Connection, from_ts: &str, to_ts: &str) -> PosResult<i64> {
        Ok(conn.query_row(
            "SELECT (SELECT COALESCE(SUM(refund_tax_reversal_paise), 0) FROM sale_returns
                     WHERE refunded_at >= ?1 AND refunded_at < ?2)
                  + (SELECT COALESCE(SUM(s.grand_total_paise), 0) FROM sales s
                     WHERE s.status = 'refunded'
                       AND COALESCE(s.refunded_at, s.created_at) >= ?1 AND COALESCE(s.refunded_at, s.created_at) < ?2
                       AND NOT EXISTS (SELECT 1 FROM sale_returns sr WHERE sr.sale_id = s.id))",
            params![from_ts, to_ts],
            |r| r.get(0),
        )?)
    }

    fn compute_day_end_metrics(conn: &Connection, business_date: &str) -> PosResult<DayEndPreview> {
        let from_ts = format!("{} 00:00:00", business_date);
        let to_next = chrono::NaiveDate::parse_from_str(business_date, "%Y-%m-%d")
            .ok()
            .and_then(|d| d.succ_opt())
            .map(|d| format!("{} 00:00:00", d.format("%Y-%m-%d")))
            .unwrap_or_else(|| format!("{} 23:59:59", business_date));

        let closed_record = conn
            .query_row(
                "SELECT id, business_date, closed_by, closed_at, bill_count, void_count, refund_count,
                        gross_sales_paise, net_sales_paise, total_tax_paise, total_discounts_paise,
                        cash_collected_paise, upi_collected_paise, card_collected_paise, bank_collected_paise,
                        refunds_paid_paise, expenses_paid_paise, notes
                 FROM day_closes WHERE business_date = ?1",
                params![business_date],
                |r| {
                    Ok(DayCloseRecord {
                        id: r.get(0)?,
                        business_date: r.get(1)?,
                        closed_by: r.get(2)?,
                        closed_at: r.get(3)?,
                        bill_count: r.get(4)?,
                        void_count: r.get(5)?,
                        refund_count: r.get(6)?,
                        gross_sales_paise: r.get(7)?,
                        net_sales_paise: r.get(8)?,
                        total_tax_paise: r.get(9)?,
                        total_discounts_paise: r.get(10)?,
                        cash_collected_paise: r.get(11)?,
                        upi_collected_paise: r.get(12)?,
                        card_collected_paise: r.get(13)?,
                        bank_collected_paise: r.get(14)?,
                        refunds_paid_paise: r.get(15)?,
                        expenses_paid_paise: r.get(16)?,
                        notes: r.get(17)?,
                    })
                },
            )
            .optional()?;
        let open_shift_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM shifts WHERE status = 'open'",
            [],
            |r| r.get(0),
        )?;
        let (bill_count, gross_sales_paise, total_discounts_paise): (i64, i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(grand_total_paise),0), COALESCE(SUM(discount_paise),0)
             FROM sales
             WHERE status IN ('completed', 'refunded') AND created_at >= ?1 AND created_at < ?2",
            params![from_ts, to_next],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let total_tax_paise: i64 = conn.query_row(
            &format!(
                "SELECT COALESCE(SUM(sign * (cgst_paise + sgst_paise + igst_paise)), 0) FROM {} WHERE at >= ?1 AND at < ?2",
                Self::SOLD_AND_RETURNED
            ),
            params![from_ts, to_next],
            |r| r.get(0),
        )?;
        let void_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sales
             WHERE status = 'voided' AND COALESCE(voided_at, created_at) >= ?1 AND COALESCE(voided_at, created_at) < ?2",
            params![from_ts, to_next],
            |r| r.get(0),
        )?;
        let refund_count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sale_returns WHERE refunded_at >= ?1 AND refunded_at < ?2",
            params![from_ts, to_next],
            |r| r.get(0),
        )?;
        let returns_reversal_paise = Self::returned_value(conn, &from_ts, &to_next)?;
        let (cash_col, upi_col, card_col, bank_col, refunds_paid): (i64, i64, i64, i64, i64) =
            conn.query_row(
                "SELECT
                    COALESCE(SUM(CASE WHEN payment_method='cash' AND COALESCE(kind,'payment')='payment' THEN amount_paise ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN payment_method='upi'  AND COALESCE(kind,'payment')='payment' THEN amount_paise ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN payment_method='card' AND COALESCE(kind,'payment')='payment' THEN amount_paise ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN payment_method='bank' AND COALESCE(kind,'payment')='payment' THEN amount_paise ELSE 0 END),0),
                    COALESCE(SUM(CASE WHEN COALESCE(kind,'payment')='refund' THEN amount_paise ELSE 0 END),0)
                 FROM (SELECT payment_method, kind, amount_paise, paid_at, voided_at, created_at FROM sale_payments
                   UNION ALL
                   SELECT payment_method, 'payment', amount_paise, paid_at, voided_at, created_at FROM customer_payments)
                 WHERE paid_at BETWEEN ?1 AND ?1 || '~' AND COALESCE(voided_at, '') = ''",
                params![business_date],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
        let expenses_paid_only: i64 = conn.query_row(
            "SELECT COALESCE(SUM(amount_paise),0) FROM expense_payments
             WHERE paid_at BETWEEN ?1 AND ?1 || '~' AND COALESCE(voided_at, '') = ''",
            params![business_date],
            |r| r.get(0),
        )?;
        let stock_purchases_paid: i64 = conn.query_row(
            "SELECT COALESCE(SUM(amount_paise),0) FROM stock_purchase_payments
             WHERE paid_at BETWEEN ?1 AND ?1 || '~' AND COALESCE(voided_at, '') = ''",
            params![business_date],
            |r| r.get(0),
        )?;
        let supplier_direct_paid: i64 = conn.query_row(
            "SELECT COALESCE(SUM(amount_paise),0) FROM supplier_payments
             WHERE paid_at BETWEEN ?1 AND ?1 || '~' AND COALESCE(voided_at, '') = '' AND COALESCE(is_historical, 0) = 0",
            params![business_date],
            |r| r.get(0),
        )?;
        let expenses_paid = expenses_paid_only + stock_purchases_paid + supplier_direct_paid;
        let net_sales_paise = gross_sales_paise.saturating_sub(returns_reversal_paise);

        Ok(DayEndPreview {
            business_date: business_date.to_string(),
            is_closed: closed_record.is_some(),
            closed_record,
            open_shift_count,
            bill_count,
            void_count,
            refund_count,
            gross_sales_paise,
            net_sales_paise,
            total_tax_paise,
            total_discounts_paise,
            cash_collected_paise: cash_col,
            upi_collected_paise: upi_col,
            card_collected_paise: card_col,
            bank_collected_paise: bank_col,
            refunds_paid_paise: refunds_paid,
            expenses_paid_paise: expenses_paid,
        })
    }

    pub fn preview_day_end(&self, token: &str, business_date: Option<&str>) -> PosResult<DayEndPreview> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let date = match business_date.map(|s| s.trim()).filter(|s| !s.is_empty()) {
            Some(s) => Self::validate_iso_date(s)?,
            None => Self::today_str(),
        };
        Self::compute_day_end_metrics(&conn, &date)
    }

    pub fn close_day(&self, token: &str, req: CloseDayRequest) -> PosResult<DayCloseRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let date = if req.business_date.trim().is_empty() {
            Self::today_str()
        } else {
            Self::validate_iso_date(&req.business_date)?
        };
        if date > Self::today_str() {
            return Err(PosError::Validation("Cannot close a future business date".into()));
        }
        let preview = Self::compute_day_end_metrics(&conn, &date)?;
        if preview.is_closed {
            return Err(PosError::Conflict(format!(
                "Business day {} is already closed",
                date
            )));
        }
        if preview.open_shift_count > 0 {
            return Err(PosError::Conflict(format!(
                "Cannot finalize day-end while {} shift(s) are still open. Close all shifts first.",
                preview.open_shift_count
            )));
        }
        let now = Self::now_str();
        let z_json = serde_json::to_string(&preview)?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO day_closes (
                business_date, closed_by, closed_at, bill_count, void_count, refund_count,
                gross_sales_paise, net_sales_paise, total_tax_paise, total_discounts_paise,
                cash_collected_paise, upi_collected_paise, card_collected_paise, bank_collected_paise,
                refunds_paid_paise, expenses_paid_paise, notes, z_report_json
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
            params![
                date,
                admin.display_name,
                now,
                preview.bill_count,
                preview.void_count,
                preview.refund_count,
                preview.gross_sales_paise,
                preview.net_sales_paise,
                preview.total_tax_paise,
                preview.total_discounts_paise,
                preview.cash_collected_paise,
                preview.upi_collected_paise,
                preview.card_collected_paise,
                preview.bank_collected_paise,
                preview.refunds_paid_paise,
                preview.expenses_paid_paise,
                req.notes.trim(),
                z_json
            ],
        )?;
        let id = tx.last_insert_rowid();
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "DAY_CLOSE",
            "day_close",
            &date,
            &format!(
                "Closed day {} (bills={}, gross=Rs.{}, net=Rs.{})",
                date,
                preview.bill_count,
                rs(preview.gross_sales_paise),
                rs(preview.net_sales_paise)
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(DayCloseRecord {
            id,
            business_date: date,
            closed_by: admin.display_name,
            closed_at: now,
            bill_count: preview.bill_count,
            void_count: preview.void_count,
            refund_count: preview.refund_count,
            gross_sales_paise: preview.gross_sales_paise,
            net_sales_paise: preview.net_sales_paise,
            total_tax_paise: preview.total_tax_paise,
            total_discounts_paise: preview.total_discounts_paise,
            cash_collected_paise: preview.cash_collected_paise,
            upi_collected_paise: preview.upi_collected_paise,
            card_collected_paise: preview.card_collected_paise,
            bank_collected_paise: preview.bank_collected_paise,
            refunds_paid_paise: preview.refunds_paid_paise,
            expenses_paid_paise: preview.expenses_paid_paise,
            notes: req.notes.trim().to_string(),
        })
    }

    pub fn list_day_closes(&self, token: &str, limit: i64) -> PosResult<Vec<DayCloseRecord>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT id, business_date, closed_by, closed_at, bill_count, void_count, refund_count,
                    gross_sales_paise, net_sales_paise, total_tax_paise, total_discounts_paise,
                    cash_collected_paise, upi_collected_paise, card_collected_paise, bank_collected_paise,
                    refunds_paid_paise, expenses_paid_paise, notes
             FROM day_closes ORDER BY business_date DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 5000)], |r| {
            Ok(DayCloseRecord {
                id: r.get(0)?,
                business_date: r.get(1)?,
                closed_by: r.get(2)?,
                closed_at: r.get(3)?,
                bill_count: r.get(4)?,
                void_count: r.get(5)?,
                refund_count: r.get(6)?,
                gross_sales_paise: r.get(7)?,
                net_sales_paise: r.get(8)?,
                total_tax_paise: r.get(9)?,
                total_discounts_paise: r.get(10)?,
                cash_collected_paise: r.get(11)?,
                upi_collected_paise: r.get(12)?,
                card_collected_paise: r.get(13)?,
                bank_collected_paise: r.get(14)?,
                refunds_paid_paise: r.get(15)?,
                expenses_paid_paise: r.get(16)?,
                notes: r.get(17)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    // -------------------------------------------------------------------------
    // Schema v5: Suppliers & Bulk Stock-In Purchase Bills (Admin Only)
    // -------------------------------------------------------------------------

    pub fn list_suppliers(
        &self,
        token: &str,
        search: Option<&str>,
    ) -> PosResult<Vec<SupplierRecord>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let q = search.unwrap_or("").trim().to_ascii_lowercase();
        let mut stmt = conn.prepare(
            "SELECT s.id, s.name, s.phone, s.gstin, s.address, s.notes, s.created_at,
                    COALESCE(s.opening_balance_paise, 0),
                    COALESCE(s.opening_balance_date, ''),
                    COALESCE((SELECT SUM(sp.amount_paise) FROM supplier_payments sp
                              WHERE sp.supplier_id = s.id AND COALESCE(sp.voided_at, '') = ''), 0),
                    COALESCE(SUM(CASE WHEN p.status != 'voided' THEN p.total_paise ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN p.status != 'voided' THEN p.balance_due_paise ELSE 0 END), 0),
                    COUNT(CASE WHEN p.status != 'voided' THEN p.id END),
                    (SELECT COUNT(*) FROM supplier_products sp WHERE sp.supplier_id = s.id)
             FROM suppliers s
             LEFT JOIN stock_purchases p ON p.supplier_id = s.id
             WHERE COALESCE(s.active, 1) = 1
             GROUP BY s.id
             ORDER BY LOWER(s.name) ASC, s.id DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            let opening_balance_paise: i64 = r.get(7)?;
            let opening_balance_date: String = r.get(8)?;
            let opening_paid_paise: i64 = r.get(9)?;
            let bill_due_paise: i64 = r.get(11)?;
            let opening_due_paise = opening_balance_paise - opening_paid_paise;
            Ok(SupplierRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                phone: r.get(2)?,
                gstin: r.get(3)?,
                address: r.get(4)?,
                notes: r.get(5)?,
                created_at: r.get(6)?,
                opening_balance_paise,
                opening_balance_date,
                opening_paid_paise,
                opening_due_paise,
                total_billed_paise: r.get(10)?,
                total_due_paise: bill_due_paise + opening_due_paise,
                bill_count: r.get(12)?,
                product_count: r.get(13)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            let rec = row?;
            if !q.is_empty() {
                let hay = format!("{} {} {}", rec.name, rec.phone, rec.gstin).to_ascii_lowercase();
                if !hay.contains(&q) {
                    continue;
                }
            }
            out.push(rec);
        }
        Ok(out)
    }

    pub fn upsert_supplier(
        &self,
        token: &str,
        req: UpsertSupplierRequest,
    ) -> PosResult<SupplierRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(PosError::Validation("Supplier / receiver name is required".into()));
        }
        let stored_gstin = Self::stored_gstin(&conn, "suppliers", req.id)?;
        let gstin = Self::validate_gstin(&req.gstin, &stored_gstin)?;
        if let Some(ob) = req.opening_balance_paise {
            Self::check_amount(ob, "Opening balance")?;
            if ob < 0 {
                return Err(PosError::Validation("Opening balance cannot be negative".into()));
            }
        }
        let ob_date_opt = req.opening_balance_date.as_deref().map(|s| s.trim().to_string());
        if let Some(ref d) = ob_date_opt {
            if !d.is_empty() {
                if d.len() != 10 {
                    return Err(PosError::Validation("Opening balance date must be YYYY-MM-DD".into()));
                }
                let today = Self::today_str();
                if d.as_str() > today.as_str() {
                    return Err(PosError::Validation("Opening balance date cannot be in the future".into()));
                }
            }
        }
        let dup_name: i64 = conn.query_row(
            "SELECT COUNT(*) FROM suppliers WHERE LOWER(TRIM(name)) = LOWER(TRIM(?1)) AND id != COALESCE(?2, -1)",
            params![name, req.id],
            |r| r.get(0),
        )?;
        if dup_name > 0 {
            return Err(PosError::Conflict(format!(
                "A supplier named '{}' already exists",
                name
            )));
        }
        if !gstin.is_empty() {
            let dup_gstin: i64 = conn.query_row(
                "SELECT COUNT(*) FROM suppliers WHERE UPPER(TRIM(gstin)) = ?1 AND id != COALESCE(?2, -1)",
                params![gstin, req.id],
                |r| r.get(0),
            )?;
            if dup_gstin > 0 {
                return Err(PosError::Conflict(format!(
                    "A supplier with GSTIN '{}' already exists",
                    gstin
                )));
            }
        }
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        let id = if let Some(sid) = req.id {
            let (cur_ob, cur_ob_date): (i64, String) = tx
                .query_row(
                    "SELECT COALESCE(opening_balance_paise, 0), COALESCE(opening_balance_date, '') FROM suppliers WHERE id = ?1",
                    params![sid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or_else(|| PosError::NotFound("Supplier not found".into()))?;
            let new_ob = req.opening_balance_paise.unwrap_or(cur_ob);
            let new_ob_date = ob_date_opt.unwrap_or(cur_ob_date);
            tx.execute(
                "UPDATE suppliers SET name = ?1, phone = ?2, gstin = ?3, address = ?4, notes = ?5,
                        opening_balance_paise = ?6, opening_balance_date = ?7, active = 1
                 WHERE id = ?8",
                params![name, req.phone.trim(), gstin, req.address.trim(), req.notes.trim(), new_ob, new_ob_date, sid],
            )?;
            sid
        } else {
            let new_ob = req.opening_balance_paise.unwrap_or(0);
            let new_ob_date = ob_date_opt.unwrap_or_default();
            tx.execute(
                "INSERT INTO suppliers (name, phone, gstin, address, notes, opening_balance_paise, opening_balance_date, active, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8)",
                params![name, req.phone.trim(), gstin, req.address.trim(), req.notes.trim(), new_ob, new_ob_date, now],
            )?;
            tx.last_insert_rowid()
        };
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            if req.id.is_some() { "SUPPLIER_UPDATE" } else { "SUPPLIER_CREATE" },
            "supplier",
            &id.to_string(),
            &format!("Saved supplier {}", name),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        let rec = conn.query_row(
            "SELECT s.id, s.name, s.phone, s.gstin, s.address, s.notes, s.created_at,
                    COALESCE(s.opening_balance_paise, 0),
                    COALESCE(s.opening_balance_date, ''),
                    COALESCE((SELECT SUM(sp.amount_paise) FROM supplier_payments sp
                              WHERE sp.supplier_id = s.id AND COALESCE(sp.voided_at, '') = ''), 0),
                    COALESCE(SUM(CASE WHEN p.status != 'voided' THEN p.total_paise ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN p.status != 'voided' THEN p.balance_due_paise ELSE 0 END), 0),
                    COUNT(CASE WHEN p.status != 'voided' THEN p.id END),
                    (SELECT COUNT(*) FROM supplier_products sp WHERE sp.supplier_id = s.id)
             FROM suppliers s
             LEFT JOIN stock_purchases p ON p.supplier_id = s.id
             WHERE s.id = ?1
             GROUP BY s.id",
            params![id],
            |r| {
                let opening_balance_paise: i64 = r.get(7)?;
                let opening_balance_date: String = r.get(8)?;
                let opening_paid_paise: i64 = r.get(9)?;
                let bill_due_paise: i64 = r.get(11)?;
                let opening_due_paise = opening_balance_paise - opening_paid_paise;
                Ok(SupplierRecord {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    phone: r.get(2)?,
                    gstin: r.get(3)?,
                    address: r.get(4)?,
                    notes: r.get(5)?,
                    created_at: r.get(6)?,
                    opening_balance_paise,
                    opening_balance_date,
                    opening_paid_paise,
                    opening_due_paise,
                    total_billed_paise: r.get(10)?,
                    total_due_paise: bill_due_paise + opening_due_paise,
                    bill_count: r.get(12)?,
                    product_count: r.get(13)?,
                })
            },
        )?;
        Ok(rec)
    }

    pub fn delete_supplier(&self, token: &str, id: i64) -> PosResult<()> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        let (name, opening_bal): (String, i64) = tx
            .query_row(
                "SELECT name, COALESCE(opening_balance_paise, 0) FROM suppliers WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Supplier not found".into()))?;
        let (due_paise, bill_count): (i64, i64) = tx.query_row(
            "SELECT COALESCE(SUM(CASE WHEN status != 'voided' THEN balance_due_paise ELSE 0 END), 0),
                    COUNT(*)
             FROM stock_purchases WHERE supplier_id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let (direct_paid, direct_pay_count): (i64, i64) = tx.query_row(
            "SELECT COALESCE(SUM(CASE WHEN COALESCE(voided_at, '') = '' THEN amount_paise ELSE 0 END), 0),
                    COUNT(*)
             FROM supplier_payments WHERE supplier_id = ?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let opening_due = opening_bal - direct_paid;
        let net_due = due_paise + opening_due;
        if due_paise > 0 || opening_due > 0 {
            return Err(PosError::Conflict(format!(
                "Cannot delete supplier '{}' with unpaid balance due of Rs.{}. Settle or void open bills/opening balance first.",
                name,
                rs(net_due.max(due_paise.max(opening_due)))
            )));
        }
        if bill_count > 0 || direct_pay_count > 0 {
            tx.execute("UPDATE suppliers SET active = 0 WHERE id = ?1", params![id])?;
            Self::log_activity(
                &tx,
                Some(admin.id),
                &admin.username,
                admin.role.as_str(),
                "SUPPLIER_ARCHIVE",
                "supplier",
                &id.to_string(),
                &format!("Archived supplier {} (has {} bill(s) / {} payment(s))", name, bill_count, direct_pay_count),
            );
        } else {
            tx.execute("DELETE FROM suppliers WHERE id = ?1", params![id])?;
            Self::log_activity(
                &tx,
                Some(admin.id),
                &admin.username,
                admin.role.as_str(),
                "SUPPLIER_DELETE",
                "supplier",
                &id.to_string(),
                &format!("Deleted supplier {}", name),
            );
        }
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    fn fetch_stock_purchase_by_id(conn: &Connection, id: i64) -> PosResult<StockPurchaseRecord> {
        let mut rec = conn
            .query_row(
                "SELECT id, bill_no, purchase_date, due_date, supplier_id, supplier_name,
                        supplier_phone, supplier_gstin, supplier_address, total_paise,
                        paid_amount_paise, balance_due_paise, status, payment_method,
                        notes, created_by, created_at,
                        COALESCE(voided_at, ''), COALESCE(void_reason, ''), COALESCE(voided_by, ''),
                        extra_expense_paise, extra_expense_note, extra_expenses, round_off_paise,
                        gst_mode, gst_rate_bps, gst_paise
                 FROM stock_purchases WHERE id = ?1",
                params![id],
                |r| {
                    let extra_paise: i64 = r.get(20)?;
                    let extra_note: String = r.get(21)?;
                    let mut extras: Vec<ExtraExpense> = serde_json::from_str(&r.get::<_, String>(22)?).unwrap_or_default();
                    if extras.is_empty() && extra_paise > 0 {
                        extras.push(ExtraExpense { note: extra_note.clone(), amount_paise: extra_paise });
                    }
                    Ok(StockPurchaseRecord {
                        id: r.get(0)?,
                        bill_no: r.get(1)?,
                        purchase_date: r.get(2)?,
                        due_date: r.get(3)?,
                        supplier_id: r.get(4)?,
                        supplier_name: r.get(5)?,
                        supplier_phone: r.get(6)?,
                        supplier_gstin: r.get(7)?,
                        supplier_address: r.get(8)?,
                        total_paise: r.get(9)?,
                        paid_amount_paise: r.get(10)?,
                        balance_due_paise: r.get(11)?,
                        status: r.get(12)?,
                        payment_method: r.get(13)?,
                        item_count: 0,
                        notes: r.get(14)?,
                        created_by: r.get(15)?,
                        created_at: r.get(16)?,
                        voided_at: r.get(17)?,
                        void_reason: r.get(18)?,
                        voided_by: r.get(19)?,
                        extra_expense_paise: extra_paise,
                        extra_expense_note: extra_note,
                        extra_expenses: extras,
                        round_off_paise: r.get(23)?,
                        gst_mode: r.get(24)?,
                        gst_rate_bps: r.get(25)?,
                        gst_paise: r.get(26)?,
                        items: Vec::new(),
                        payments: Vec::new(),
                    })
                },
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Stock-in purchase bill not found".into()))?;

        let mut istmt = conn.prepare(
            "SELECT id, purchase_id, product_id, sku, name, unit, qty, unit_cost_paise, line_total_paise, updated_cost, discount_paise,
                    gst_rate_bps
             FROM stock_purchase_items WHERE purchase_id = ?1 ORDER BY id ASC",
        )?;
        rec.items = istmt
            .query_map(params![id], |r| {
                Ok(StockPurchaseItemRecord {
                    id: r.get(0)?,
                    purchase_id: r.get(1)?,
                    product_id: r.get(2)?,
                    sku: r.get(3)?,
                    name: r.get(4)?,
                    unit: r.get(5)?,
                    qty: r.get(6)?,
                    unit_cost_paise: r.get(7)?,
                    line_total_paise: r.get(8)?,
                    updated_cost: r.get::<_, i64>(9)? != 0,
                    discount_paise: r.get(10)?,
                    gst_rate_bps: r.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        rec.item_count = rec.items.len() as i64;

        let bill_no_copy = rec.bill_no.clone();
        let mut pstmt = conn.prepare(
            "SELECT id, purchase_id, amount_paise, payment_method, paid_at, notes, created_by,
                    COALESCE(voided_at, ''), COALESCE(void_reason, ''), COALESCE(voided_by, '')
             FROM stock_purchase_payments WHERE purchase_id = ?1 ORDER BY paid_at DESC, id DESC",
        )?;
        rec.payments = pstmt
            .query_map(params![id], |r| {
                Ok(StockPurchasePaymentRecord {
                    id: r.get(0)?,
                    purchase_id: r.get(1)?,
                    bill_no: bill_no_copy.clone(),
                    amount_paise: r.get(2)?,
                    payment_method: r.get(3)?,
                    paid_at: r.get(4)?,
                    notes: r.get(5)?,
                    created_by: r.get(6)?,
                    voided_at: r.get(7)?,
                    void_reason: r.get(8)?,
                    voided_by: r.get(9)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(rec)
    }

    pub fn list_stock_purchases(
        &self,
        token: &str,
        search: Option<&str>,
        from: Option<&str>,
        to: Option<&str>,
        limit: i64,
    ) -> PosResult<Vec<StockPurchaseRecord>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let mut sql = String::from(
            "SELECT p.id, p.bill_no, p.purchase_date, p.due_date, p.supplier_id, p.supplier_name,
                    p.supplier_phone, p.supplier_gstin, p.supplier_address, p.total_paise,
                    p.paid_amount_paise, p.balance_due_paise, p.status, p.payment_method,
                    p.notes, p.created_by, p.created_at,
                    (SELECT COUNT(*) FROM stock_purchase_items i WHERE i.purchase_id = p.id),
                    COALESCE(p.voided_at, ''), COALESCE(p.void_reason, ''), COALESCE(p.voided_by, ''),
                    p.extra_expense_paise, p.extra_expense_note, p.round_off_paise,
                    p.gst_mode, p.gst_rate_bps, p.gst_paise
             FROM stock_purchases p WHERE 1=1",
        );
        let mut args: Vec<String> = Vec::new();
        if let Some(f) = from.map(str::trim).filter(|s| !s.is_empty()) {
            sql.push_str(" AND p.purchase_date >= ?");
            args.push(f.to_string());
        }
        if let Some(t) = to.map(str::trim).filter(|s| !s.is_empty()) {
            sql.push_str(" AND p.purchase_date <= ?");
            args.push(t.to_string());
        }
        if let Some(q) = search.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
            let pat = format!("%{}%", q);
            sql.push_str(" AND (LOWER(p.bill_no) LIKE ? OR LOWER(p.supplier_name) LIKE ? OR LOWER(p.supplier_phone) LIKE ? OR LOWER(p.supplier_gstin) LIKE ?)");
            args.push(pat.clone());
            args.push(pat.clone());
            args.push(pat.clone());
            args.push(pat);
        }
        sql.push_str(&format!(
            " ORDER BY p.purchase_date DESC, p.id DESC LIMIT {}",
            limit.clamp(1, 5000)
        ));
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), |r| {
            Ok(StockPurchaseRecord {
                id: r.get(0)?,
                bill_no: r.get(1)?,
                purchase_date: r.get(2)?,
                due_date: r.get(3)?,
                supplier_id: r.get(4)?,
                supplier_name: r.get(5)?,
                supplier_phone: r.get(6)?,
                supplier_gstin: r.get(7)?,
                supplier_address: r.get(8)?,
                total_paise: r.get(9)?,
                paid_amount_paise: r.get(10)?,
                balance_due_paise: r.get(11)?,
                status: r.get(12)?,
                payment_method: r.get(13)?,
                notes: r.get(14)?,
                created_by: r.get(15)?,
                created_at: r.get(16)?,
                item_count: r.get(17)?,
                voided_at: r.get(18)?,
                void_reason: r.get(19)?,
                voided_by: r.get(20)?,
                extra_expense_paise: r.get(21)?,
                extra_expense_note: r.get(22)?,
                extra_expenses: Vec::new(),
                round_off_paise: r.get(23)?,
                gst_mode: r.get(24)?,
                gst_rate_bps: r.get(25)?,
                gst_paise: r.get(26)?,
                items: Vec::new(),
                payments: Vec::new(),
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_stock_purchase(&self, token: &str, id: i64) -> PosResult<StockPurchaseRecord> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        Self::fetch_stock_purchase_by_id(&conn, id)
    }

    pub fn create_stock_purchase(
        &self,
        token: &str,
        req: CreateStockPurchaseRequest,
    ) -> PosResult<StockPurchaseRecord> {
        self.save_stock_purchase(token, req, None)
    }

    /// Corrects a saved bill, for example to add items that were missed. Stock moves by the difference.
    /// Payments stay as they are, so a higher total becomes balance due.
    pub fn update_stock_purchase(
        &self,
        token: &str,
        req: UpdateStockPurchaseRequest,
    ) -> PosResult<StockPurchaseRecord> {
        self.save_stock_purchase(token, req.bill, Some(req.purchase_id))
    }

    fn save_stock_purchase(
        &self,
        token: &str,
        req: CreateStockPurchaseRequest,
        edit_id: Option<i64>,
    ) -> PosResult<StockPurchaseRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let old = match edit_id {
            Some(id) => Some(Self::fetch_stock_purchase_by_id(&conn, id)?),
            None => None,
        };
        if old.as_ref().map_or(false, |o| o.status == "voided") {
            return Err(PosError::Conflict("A voided stock-in bill cannot be edited".into()));
        }
        if req.items.is_empty() {
            return Err(PosError::Validation(
                "Add at least one product line to create a stock-in bill".into(),
            ));
        }
        let today = Self::today_str();
        let purchase_date = if req.purchase_date.trim().is_empty() {
            today.clone()
        } else {
            Self::validate_iso_date(&req.purchase_date)?
        };
        if purchase_date > today {
            return Err(PosError::Validation(
                "Stock-in bill date cannot be in the future".into(),
            ));
        }
        // A closed day counts what was paid, which an edit does not touch. Only moving the bill is locked.
        match &old {
            Some(o) if o.purchase_date == purchase_date => {}
            Some(o) => {
                Self::ensure_day_open(&conn, &o.purchase_date)?;
                Self::ensure_day_open(&conn, &purchase_date)?;
                if let Some(pay) = o.payments.iter().find(|p| p.voided_at.is_empty() && p.paid_at[..] < purchase_date[..]) {
                    return Err(PosError::Validation(format!(
                        "The bill date cannot be after its payment of {}. Void that payment first.",
                        pay.paid_at
                    )));
                }
            }
            None => Self::ensure_day_open(&conn, &purchase_date)?,
        }
        let due_date = if req.due_date.trim().is_empty() {
            String::new()
        } else {
            Self::validate_iso_date(&req.due_date)?
        };
        let method = if req.payment_method.trim().is_empty() {
            "cash".to_string()
        } else {
            req.payment_method.trim().to_ascii_lowercase()
        };
        if !matches!(method.as_str(), "cash" | "upi" | "card" | "bank") {
            return Err(PosError::Validation(
                "Invalid payment method (use cash, upi, card, or bank)".into(),
            ));
        }

        let mut sup_name = req.supplier_name.trim().to_string();
        let mut sup_phone = req.supplier_phone.trim().to_string();
        let mut sup_gstin = Self::validate_gstin(
            &req.supplier_gstin,
            &Self::stored_gstin(&conn, "suppliers", req.supplier_id)?,
        )?;
        let mut sup_addr = req.supplier_address.trim().to_string();
        if let Some(sid) = req.supplier_id {
            let row: Option<(String, String, String, String)> = conn
                .query_row(
                    "SELECT name, phone, gstin, address FROM suppliers WHERE id = ?1",
                    params![sid],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((rn, rp, rg, ra)) = row else {
                return Err(PosError::NotFound("Selected supplier not found".into()));
            };
            if !sup_name.is_empty() && !sup_name.eq_ignore_ascii_case(rn.trim()) {
                return Err(PosError::Validation(format!(
                    "Supplier name '{}' does not match selected supplier '{}'. Reset the dropdown to create a new supplier.",
                    sup_name, rn
                )));
            }
            if sup_name.is_empty() {
                sup_name = rn;
            }
            if sup_phone.is_empty() {
                sup_phone = rp;
            }
            if sup_gstin.is_empty() {
                sup_gstin = rg;
            }
            if sup_addr.is_empty() {
                sup_addr = ra;
            }
        }
        if sup_name.is_empty() {
            return Err(PosError::Validation(
                "Supplier / receiver name is required".into(),
            ));
        }

        struct ValidLine {
            product_id: i64,
            sku: String,
            name: String,
            unit: String,
            qty: f64,
            unit_cost_paise: i64,
            /// What one unit really cost after the line's discount.
            net_unit_cost_paise: i64,
            discount_paise: i64,
            line_total_paise: i64,
            gst_rate_bps: i32,
            update_product_cost: bool,
        }

        let good_rate = |bps: i32| (0..=crate::gst::MAX_GST_RATE_BPS).contains(&bps);
        let gst_on = |paise: i64, bps: i32| ((paise as i128 * bps as i128 + 5000) / 10000) as i64;
        let by_product = match req.gst_mode.as_str() {
            "" | "total" => false,
            "product" => true,
            _ => return Err(PosError::Validation("Unknown GST option".into())),
        };
        let mut gst_paise: i64 = 0;
        if by_product {
            let gone = old.iter().flat_map(|o| &o.items).filter(|it| it.product_id.is_none());
            gst_paise = gone.map(|it| gst_on(it.line_total_paise, it.gst_rate_bps)).sum();
        }

        let mut lines: Vec<ValidLine> = Vec::with_capacity(req.items.len());
        // Lines whose product no longer exists cannot be edited, so they stay on the bill.
        let mut total_paise: i64 = old
            .iter()
            .flat_map(|o| &o.items)
            .filter(|it| it.product_id.is_none())
            .map(|it| it.line_total_paise)
            .sum();
        for it in &req.items {
            if !it.qty.is_finite() || it.qty <= 0.0 || it.qty > 1_000_000.0 {
                return Err(PosError::Validation(
                    "Stock-in quantity must be a positive number".into(),
                ));
            }
            Self::check_amount(it.unit_cost_paise, "Unit cost")?;
            if it.unit_cost_paise < 0 {
                return Err(PosError::Validation(
                    "Unit cost price cannot be negative".into(),
                ));
            }
            let (sku, name, unit): (String, String, String) = conn
                .query_row(
                    "SELECT sku, name, unit FROM products WHERE id = ?1",
                    params![it.product_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| PosError::NotFound(format!("Product #{} not found", it.product_id)))?;
            let qty_milli = (it.qty * 1000.0).round() as i128;
            let line_total_128 = (qty_milli * it.unit_cost_paise as i128 + 500) / 1000;
            let gross = i64::try_from(line_total_128)
                .map_err(|_| PosError::Validation("Line total exceeds supported range".into()))?;
            if it.discount_paise < 0 || it.discount_paise > gross {
                return Err(PosError::Validation(format!(
                    "Discount on '{}' must be between 0 and Rs.{}",
                    name,
                    rs(gross)
                )));
            }
            let line_total = gross - it.discount_paise;
            let net_unit_cost_paise = if it.discount_paise == 0 {
                it.unit_cost_paise
            } else {
                // A discount above zero means gross, and so qty_milli, is above zero.
                ((line_total as i128 * 1000 + qty_milli / 2) / qty_milli) as i64
            };
            total_paise = total_paise
                .checked_add(line_total)
                .ok_or_else(|| PosError::Validation("Bill total exceeds supported range".into()))?;
            Self::check_amount(total_paise, "Bill total")?;
            let gst_rate_bps = if by_product { it.gst_rate_bps } else { 0 };
            if !good_rate(gst_rate_bps) {
                return Err(PosError::Validation(format!("GST rate of '{}' must be between 0% and 40%", name)));
            }
            gst_paise += gst_on(line_total, gst_rate_bps);
            lines.push(ValidLine {
                product_id: it.product_id,
                sku,
                name,
                unit,
                qty: (it.qty * 1000.0).round() / 1000.0,
                unit_cost_paise: it.unit_cost_paise,
                net_unit_cost_paise,
                discount_paise: it.discount_paise,
                line_total_paise: line_total,
                gst_rate_bps,
                update_product_cost: it.update_product_cost,
            });
        }
        let mut gst_rate_bps = 0;
        if req.gst_mode == "total" {
            if !good_rate(req.gst_rate_bps) {
                return Err(PosError::Validation("GST rate must be between 0% and 40%".into()));
            }
            gst_rate_bps = req.gst_rate_bps;
            gst_paise = if gst_rate_bps > 0 { gst_on(total_paise, gst_rate_bps) } else { req.gst_paise };
            if gst_paise < 0 || gst_paise > gst_on(total_paise, crate::gst::MAX_GST_RATE_BPS) {
                return Err(PosError::Validation("GST amount must be between 0 and 40% of the items".into()));
            }
        }
        total_paise += gst_paise;
        let mut extras = req.extra_expenses.clone();
        if extras.is_empty() {
            extras.push(ExtraExpense { note: req.extra_expense_note.clone(), amount_paise: req.extra_expense_paise });
        }
        extras.retain(|e| e.amount_paise != 0);
        if extras.len() > 20 {
            return Err(PosError::Validation("A bill can have up to 20 extra expenses".into()));
        }
        let mut extra_paise: i64 = 0;
        for e in &mut extras {
            if e.amount_paise < 0 {
                return Err(PosError::Validation("Extra expense cannot be negative".into()));
            }
            Self::check_amount(e.amount_paise, "Extra expense")?;
            extra_paise += e.amount_paise;
            e.note = e.note.trim().chars().take(80).collect();
            if e.note.is_empty() {
                e.note = "Extra expense".into();
            }
        }
        if !(-1000..=1000).contains(&req.round_off_paise) {
            return Err(PosError::Validation("Round off can be at most Rs.10.00 up or down".into()));
        }
        total_paise += extra_paise + req.round_off_paise;
        Self::check_amount(total_paise, "Bill total")?;
        let extra_note = extras.iter().map(|e| e.note.as_str()).collect::<Vec<_>>().join(", ");
        let extras_json = if extras.len() > 1 { serde_json::to_string(&extras)? } else { String::new() };
        if total_paise <= 0 {
            return Err(PosError::Validation(
                "Total stock-in bill amount must be greater than zero".into(),
            ));
        }

        if let Some(o) = old.as_ref().filter(|o| o.paid_amount_paise > total_paise) {
            return Err(PosError::Validation(format!(
                "Rs.{} is already paid on this bill, more than its new total of Rs.{}. Void a payment first.",
                rs(o.paid_amount_paise),
                rs(total_paise)
            )));
        }
        let initial_paid = match &old {
            Some(o) => o.paid_amount_paise,
            None => req.initial_paid_paise.unwrap_or(total_paise),
        };
        if initial_paid < 0 || initial_paid > total_paise {
            return Err(PosError::Validation(
                "Paid Now amount must be between 0 and total bill amount".into(),
            ));
        }
        let bal = total_paise - initial_paid;
        let status = if bal == 0 {
            "paid"
        } else if initial_paid > 0 {
            "partial"
        } else {
            "unpaid"
        };

        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;

        let supplier_id = if let Some(sid) = req.supplier_id {
            tx.execute("UPDATE suppliers SET active = 1 WHERE id = ?1 AND COALESCE(active, 1) = 0", params![sid])?;
            Some(sid)
        } else {
            let existing_id: Option<i64> = tx
                .query_row(
                    "SELECT id FROM suppliers WHERE LOWER(TRIM(name)) = LOWER(TRIM(?1)) LIMIT 1",
                    params![sup_name],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(eid) = existing_id {
                tx.execute("UPDATE suppliers SET active = 1 WHERE id = ?1 AND COALESCE(active, 1) = 0", params![eid])?;
                Some(eid)
            } else {
                tx.execute(
                    "INSERT INTO suppliers (name, phone, gstin, address, notes, active, created_at)
                     VALUES (?1, ?2, ?3, ?4, '', 1, ?5)",
                    params![sup_name, sup_phone, sup_gstin, sup_addr, now],
                )?;
                Some(tx.last_insert_rowid())
            }
        };

        let bill_no = if !req.bill_no.trim().is_empty() {
            req.bill_no.trim().to_string()
        } else if let Some(o) = &old {
            o.bill_no.clone()
        } else {
            format!("PO-{}", now.replace(['-', ':', ' '], "").chars().take(12).collect::<String>())
        };
        if let Some(sid) = supplier_id {
            let dup_bill: i64 = tx.query_row(
                "SELECT COUNT(*) FROM stock_purchases
                 WHERE supplier_id = ?1 AND LOWER(TRIM(bill_no)) = LOWER(TRIM(?2)) AND status != 'voided'
                   AND id != ?3",
                params![sid, bill_no, edit_id.unwrap_or(0)],
                |r| r.get(0),
            )?;
            if dup_bill > 0 {
                return Err(PosError::Conflict(format!(
                    "Supplier bill '{}' already exists for '{}'. Void the existing bill first if re-entering.",
                    bill_no, sup_name
                )));
            }
        }

        if let Some(o) = &old {
            Self::apply_stock_purchase_edit(&tx, o, &req.items, supplier_id, &bill_no, &admin.display_name, &now)?;
            tx.execute(
                "UPDATE stock_purchases SET bill_no = ?1, purchase_date = ?2, due_date = ?3, supplier_id = ?4,
                    supplier_name = ?5, supplier_phone = ?6, supplier_gstin = ?7, supplier_address = ?8,
                    total_paise = ?9, balance_due_paise = ?10, status = ?11, notes = ?12,
                    extra_expense_paise = ?13, extra_expense_note = ?14, extra_expenses = ?15,
                    round_off_paise = ?16, gst_mode = ?17, gst_rate_bps = ?18, gst_paise = ?19
                 WHERE id = ?20",
                params![
                    bill_no, purchase_date, due_date, supplier_id, sup_name, sup_phone, sup_gstin, sup_addr,
                    total_paise, bal, status, req.notes.trim(), extra_paise, extra_note, extras_json, req.round_off_paise,
                    req.gst_mode, gst_rate_bps, gst_paise, o.id
                ],
            )?;
        } else {
            tx.execute(
                "INSERT INTO stock_purchases (
                    bill_no, purchase_date, due_date, supplier_id, supplier_name,
                    supplier_phone, supplier_gstin, supplier_address, total_paise,
                    paid_amount_paise, balance_due_paise, status, payment_method,
                    notes, created_by, created_at, extra_expense_paise, extra_expense_note,
                    extra_expenses, round_off_paise, gst_mode, gst_rate_bps, gst_paise
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
                params![
                    bill_no,
                    purchase_date,
                    due_date,
                    supplier_id,
                    sup_name,
                    sup_phone,
                    sup_gstin,
                    sup_addr,
                    total_paise,
                    initial_paid,
                    bal,
                    status,
                    method,
                    req.notes.trim(),
                    admin.display_name,
                    now,
                    extra_paise,
                    extra_note,
                    extras_json,
                    req.round_off_paise,
                    req.gst_mode,
                    gst_rate_bps,
                    gst_paise
                ],
            )?;
        }
        let purchase_id = edit_id.unwrap_or_else(|| tx.last_insert_rowid());

        for ln in &lines {
            tx.execute(
                "INSERT INTO stock_purchase_items (
                    purchase_id, product_id, sku, name, unit, qty, unit_cost_paise, line_total_paise, updated_cost, discount_paise,
                    gst_rate_bps
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    purchase_id,
                    ln.product_id,
                    ln.sku,
                    ln.name,
                    ln.unit,
                    ln.qty,
                    ln.unit_cost_paise,
                    ln.line_total_paise,
                    if ln.update_product_cost { 1 } else { 0 },
                    ln.discount_paise,
                    ln.gst_rate_bps
                ],
            )?;
            // On an edit, only what changed may set a price, and never over that of a later bill.
            let before = old.as_ref().and_then(|o| o.items.iter().find(|it| it.product_id == Some(ln.product_id)));
            let same_price = before.map_or(false, |it| {
                // Discounts are whole amounts, so compare what one unit came to.
                let net = |total: i64, qty: f64| (total as f64 / qty).round() as i64;
                it.unit_cost_paise == ln.unit_cost_paise && net(it.line_total_paise, it.qty) == net(ln.line_total_paise, ln.qty)
            });
            let later_bill = |updated: bool, sid: Option<i64>| -> PosResult<bool> {
                let Some(id) = edit_id else { return Ok(false) };
                Ok(tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM stock_purchase_items i JOIN stock_purchases p ON p.id = i.purchase_id
                     WHERE i.product_id = ?1 AND p.status != 'voided' AND (p.purchase_date, p.id) > (?2, ?3)
                       AND (?4 = 0 OR i.updated_cost = 1) AND (?5 IS NULL OR p.supplier_id = ?5))",
                    params![ln.product_id, purchase_date, id, updated as i64, sid],
                    |r| r.get(0),
                )?)
            };
            let same_supplier = old.as_ref().map_or(false, |o| o.supplier_id == supplier_id);
            let links_supplier = !(same_price && same_supplier) && !later_bill(false, supplier_id)?;
            let sets_cost = ln.update_product_cost
                && !(same_price && before.map_or(false, |it| it.updated_cost))
                && !later_bill(true, None)?;
            if let Some(sid) = supplier_id.filter(|_| links_supplier) {
                tx.execute(
                    "INSERT INTO supplier_products (supplier_id, product_id, last_cost_paise, supplier_sku, updated_at)
                     VALUES (?1, ?2, ?3, '', ?4)
                     ON CONFLICT(supplier_id, product_id) DO UPDATE SET
                       last_cost_paise = excluded.last_cost_paise,
                       updated_at = excluded.updated_at",
                    params![sid, ln.product_id, ln.net_unit_cost_paise, now],
                )?;
            }
            if sets_cost {
                let source = if edit_id.is_some() { "Stock-In Edit" } else { "Stock-In Bill" };
                Self::note_price_change(&tx, ln.product_id, None, ln.net_unit_cost_paise, source, &bill_no, &admin.display_name, &now)?;
                tx.execute(
                    "UPDATE products SET cost_paise = ?1, updated_at = ?2 WHERE id = ?3",
                    params![ln.net_unit_cost_paise, now, ln.product_id],
                )?;
            }
            if edit_id.is_none() {
                tx.execute(
                    "UPDATE products SET stock_qty = ROUND(stock_qty + ?1, 3), updated_at = ?2 WHERE id = ?3",
                    params![ln.qty, now, ln.product_id],
                )?;
                tx.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Stock-In Purchase', ?3, ?4, ?5)",
                    params![ln.product_id, ln.qty, bill_no, admin.display_name, now],
                )?;
            }
        }

        if initial_paid > 0 && edit_id.is_none() {
            tx.execute(
                "INSERT INTO stock_purchase_payments (purchase_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                 VALUES (?1, ?2, ?3, ?4, 'Initial payment', ?5, ?6)",
                params![purchase_id, initial_paid, method, purchase_date, admin.display_name, now],
            )?;
        }

        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            if edit_id.is_some() { "STOCK_IN_EDIT" } else { "STOCK_IN_PURCHASE" },
            "stock_purchase",
            &bill_no,
            &match &old {
                Some(o) => format!(
                    "Edited stock-in bill {} of {} from {} ({} to {} item(s), total Rs.{} to Rs.{})",
                    o.bill_no,
                    o.purchase_date,
                    o.supplier_name,
                    o.items.len(),
                    lines.len() + o.items.iter().filter(|it| it.product_id.is_none()).count(),
                    rs(o.total_paise),
                    rs(total_paise)
                ),
                None => format!(
                    "Stock-in bill {} from {} ({} item(s), total Rs.{}, paid Rs.{})",
                    bill_no,
                    sup_name,
                    lines.len(),
                    rs(total_paise),
                    rs(initial_paid)
                ),
            },
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_stock_purchase_by_id(&conn, purchase_id)
    }

    /// Moves stock by what an edit changes, and clears the old lines for the new ones.
    fn apply_stock_purchase_edit(
        tx: &Connection,
        old: &StockPurchaseRecord,
        new_items: &[StockPurchaseItemInput],
        supplier_id: Option<i64>,
        bill_no: &str,
        user_name: &str,
        now: &str,
    ) -> PosResult<()> {
        let allow_negative = Self::load_settings(tx)?.allow_negative_stock;
        let milli = |qty: f64| (qty * 1000.0).round() as i64;
        // Product -> (new minus old quantity in thousandths, still on the bill)
        let mut change: std::collections::BTreeMap<i64, (i64, bool)> = std::collections::BTreeMap::new();
        for it in &old.items {
            if let Some(pid) = it.product_id {
                change.entry(pid).or_default().0 -= milli(it.qty);
            }
        }
        for it in new_items {
            let c = change.entry(it.product_id).or_default();
            c.0 += milli(it.qty);
            c.1 = true;
        }
        for (pid, (delta, kept)) in change {
            if delta != 0 {
                let delta = delta as f64 / 1000.0;
                let (name, stock): (String, f64) =
                    tx.query_row("SELECT name, stock_qty FROM products WHERE id = ?1", params![pid], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })?;
                if delta < 0.0 && !allow_negative && stock + delta < -1e-6 {
                    return Err(PosError::Conflict(format!(
                        "Cannot take {} of '{}' off this bill: only {} left in stock",
                        -delta, name, stock
                    )));
                }
                tx.execute(
                    "UPDATE products SET stock_qty = ROUND(stock_qty + ?1, 3), updated_at = ?2 WHERE id = ?3",
                    params![delta, now, pid],
                )?;
                tx.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Stock-In Edit', ?3, ?4, ?5)",
                    params![pid, delta, bill_no, user_name, now],
                )?;
            }
            // This bill linked the product to its supplier by mistake: undo that, unless the link has another reason.
            if !kept || old.supplier_id != supplier_id {
                tx.execute(
                    "DELETE FROM supplier_products
                     WHERE supplier_id = ?1 AND product_id = ?2 AND updated_at = ?3 AND supplier_sku = ''
                       AND NOT EXISTS (SELECT 1 FROM stock_purchase_items i JOIN stock_purchases p ON p.id = i.purchase_id
                                       WHERE i.product_id = ?2 AND p.supplier_id = ?1 AND p.id != ?4 AND p.status != 'voided')",
                    params![old.supplier_id, pid, old.created_at, old.id],
                )?;
            }
        }
        tx.execute("DELETE FROM stock_purchase_items WHERE purchase_id = ?1 AND product_id IS NOT NULL", params![old.id])?;
        Ok(())
    }

    pub fn record_stock_purchase_payment(
        &self,
        token: &str,
        req: RecordStockPurchasePaymentRequest,
    ) -> PosResult<StockPurchaseRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        if req.amount_paise <= 0 {
            return Err(PosError::Validation(
                "Payment amount must be greater than zero".into(),
            ));
        }
        let method = if req.payment_method.trim().is_empty() {
            "cash".to_string()
        } else {
            req.payment_method.trim().to_ascii_lowercase()
        };
        if !matches!(method.as_str(), "cash" | "upi" | "card" | "bank") {
            return Err(PosError::Validation(
                "Invalid payment method (use cash, upi, card, or bank)".into(),
            ));
        }
        let today = Self::today_str();
        let paid_at = if req.paid_at.trim().is_empty() {
            today.clone()
        } else {
            Self::validate_iso_date(&req.paid_at)?
        };
        if paid_at > today {
            return Err(PosError::Validation(
                "Payment date cannot be in the future".into(),
            ));
        }
        let tx = conn.unchecked_transaction()?;
        let (bill_no, purchase_date, total, cur_paid, cur_status): (String, String, i64, i64, String) = tx
            .query_row(
                "SELECT bill_no, purchase_date, total_paise, paid_amount_paise, status FROM stock_purchases WHERE id = ?1",
                params![req.purchase_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Stock-in purchase bill not found".into()))?;
        if cur_status == "voided" {
            return Err(PosError::Conflict(
                "Cannot record payment on a voided stock-in bill".into(),
            ));
        }
        if !purchase_date.is_empty() && paid_at < purchase_date {
            return Err(PosError::Validation(format!(
                "Payment date ({}) cannot be earlier than the bill date ({})",
                paid_at, purchase_date
            )));
        }
        Self::ensure_day_open(&tx, &paid_at)?;
        let new_paid = cur_paid
            .checked_add(req.amount_paise)
            .ok_or_else(|| PosError::Validation("Payment overflow".into()))?;
        if new_paid > total {
            return Err(PosError::Validation(format!(
                "Payment exceeds remaining due of Rs.{}",
                rs((total - cur_paid).max(0))
            )));
        }
        let new_bal = total - new_paid;
        let status = if new_bal == 0 { "paid" } else { "partial" };
        tx.execute(
            "INSERT INTO stock_purchase_payments (purchase_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![req.purchase_id, req.amount_paise, method, paid_at, req.notes.trim(), admin.display_name, Self::now_str()],
        )?;
        tx.execute(
            "UPDATE stock_purchases SET paid_amount_paise = ?1, balance_due_paise = ?2, status = ?3 WHERE id = ?4",
            params![new_paid, new_bal, status, req.purchase_id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "STOCK_IN_PAYMENT",
            "stock_purchase",
            &bill_no,
            &format!("Paid Rs.{} via {} on {}", rs(req.amount_paise), method, bill_no),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_stock_purchase_by_id(&conn, req.purchase_id)
    }

    pub fn void_stock_purchase(
        &self,
        token: &str,
        req: VoidStockPurchaseRequest,
    ) -> PosResult<StockPurchaseRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        let reason = req.reason.trim().to_string();
        if reason.is_empty() {
            return Err(PosError::Validation("Void reason is required".into()));
        }
        let tx = conn.unchecked_transaction()?;
        let (bill_no, purchase_date, status): (String, String, String) = tx
            .query_row(
                "SELECT bill_no, purchase_date, status FROM stock_purchases WHERE id = ?1",
                params![req.purchase_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Stock-in purchase bill not found".into()))?;
        if status == "voided" {
            return Err(PosError::Conflict("Stock-in bill is already voided".into()));
        }
        Self::ensure_day_open(&tx, &purchase_date)?;
        let items: Vec<(Option<i64>, String, f64)> = {
            let mut stmt = tx.prepare(
                "SELECT product_id, name, qty FROM stock_purchase_items WHERE purchase_id = ?1",
            )?;
            let rows = stmt.query_map(params![req.purchase_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        let now = Self::now_str();
        for (pid_opt, name, qty) in items {
            if let Some(pid) = pid_opt {
                let cur_stock: f64 = tx
                    .query_row(
                        "SELECT stock_qty FROM products WHERE id = ?1",
                        params![pid],
                        |r| r.get(0),
                    )
                    .optional()?
                    .unwrap_or(0.0);
                if !settings.allow_negative_stock && cur_stock - qty < -1e-6 {
                    return Err(PosError::Conflict(format!(
                        "Cannot void bill {}: reversing {} of '{}' would make stock negative (current: {})",
                        bill_no, qty, name, cur_stock
                    )));
                }
                tx.execute(
                    "UPDATE products SET stock_qty = ROUND(stock_qty - ?1, 3), updated_at = ?2 WHERE id = ?3",
                    params![qty, now, pid],
                )?;
                tx.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Stock-In Void', ?3, ?4, ?5)",
                    params![pid, -qty, bill_no, admin.display_name, now],
                )?;
            }
        }
        tx.execute(
            "UPDATE stock_purchase_payments
             SET voided_at = ?1, void_reason = ?2, voided_by = ?3
             WHERE purchase_id = ?4 AND COALESCE(voided_at, '') = ''",
            params![now, format!("Bill voided: {}", reason), admin.display_name, req.purchase_id],
        )?;
        tx.execute(
            "UPDATE stock_purchases
             SET status = 'voided', paid_amount_paise = 0, balance_due_paise = 0,
                 voided_at = ?1, void_reason = ?2, voided_by = ?3
             WHERE id = ?4",
            params![now, reason, admin.display_name, req.purchase_id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "STOCK_IN_VOID",
            "stock_purchase",
            &bill_no,
            &format!("Voided stock-in bill {}: {}", bill_no, reason),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_stock_purchase_by_id(&conn, req.purchase_id)
    }

    pub fn void_stock_purchase_payment(
        &self,
        token: &str,
        req: VoidPaymentRequest,
    ) -> PosResult<StockPurchaseRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let reason = req.reason.trim().to_string();
        if reason.is_empty() {
            return Err(PosError::Validation("Void reason is required".into()));
        }
        let tx = conn.unchecked_transaction()?;
        let (purchase_id, amount_paise, paid_at, voided_at): (i64, i64, String, String) = tx
            .query_row(
                "SELECT purchase_id, amount_paise, paid_at, COALESCE(voided_at, '')
                 FROM stock_purchase_payments WHERE id = ?1",
                params![req.payment_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Supplier payment not found".into()))?;
        if !voided_at.is_empty() {
            return Err(PosError::Conflict("Payment is already voided".into()));
        }
        Self::ensure_day_open(&tx, &paid_at)?;
        let (bill_no, total, cur_status): (String, i64, String) = tx.query_row(
            "SELECT bill_no, total_paise, status FROM stock_purchases WHERE id = ?1",
            params![purchase_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if cur_status == "voided" {
            return Err(PosError::Conflict("Cannot void payment on an already voided bill".into()));
        }
        let now = Self::now_str();
        tx.execute(
            "UPDATE stock_purchase_payments
             SET voided_at = ?1, void_reason = ?2, voided_by = ?3
             WHERE id = ?4",
            params![now, reason, admin.display_name, req.payment_id],
        )?;
        let new_paid: i64 = tx.query_row(
            "SELECT COALESCE(SUM(amount_paise), 0)
             FROM stock_purchase_payments
             WHERE purchase_id = ?1 AND COALESCE(voided_at, '') = ''",
            params![purchase_id],
            |r| r.get(0),
        )?;
        let new_bal = (total - new_paid).max(0);
        let new_status = if new_bal == 0 {
            "paid"
        } else if new_paid > 0 {
            "partial"
        } else {
            "unpaid"
        };
        tx.execute(
            "UPDATE stock_purchases SET paid_amount_paise = ?1, balance_due_paise = ?2, status = ?3 WHERE id = ?4",
            params![new_paid, new_bal, new_status, purchase_id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "STOCK_IN_PAYMENT_VOID",
            "stock_purchase",
            &bill_no,
            &format!("Voided supplier payment #{} (Rs.{}): {}", req.payment_id, rs(amount_paise), reason),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_stock_purchase_by_id(&conn, purchase_id)
    }

    pub fn void_expense_payment(
        &self,
        token: &str,
        req: VoidPaymentRequest,
    ) -> PosResult<ExpenseRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let reason = req.reason.trim().to_string();
        if reason.is_empty() {
            return Err(PosError::Validation("Void reason is required".into()));
        }
        let tx = conn.unchecked_transaction()?;
        let (expense_id, amount_paise, paid_at, voided_at): (i64, i64, String, String) = tx
            .query_row(
                "SELECT expense_id, amount_paise, paid_at, COALESCE(voided_at, '')
                 FROM expense_payments WHERE id = ?1",
                params![req.payment_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Expense payment not found".into()))?;
        if !voided_at.is_empty() {
            return Err(PosError::Conflict("Payment is already voided".into()));
        }
        Self::ensure_day_open(&tx, &paid_at)?;
        let total: i64 = tx.query_row(
            "SELECT amount_paise FROM expenses WHERE id = ?1",
            params![expense_id],
            |r| r.get(0),
        )?;
        let now = Self::now_str();
        tx.execute(
            "UPDATE expense_payments
             SET voided_at = ?1, void_reason = ?2, voided_by = ?3
             WHERE id = ?4",
            params![now, reason, admin.display_name, req.payment_id],
        )?;
        let new_paid: i64 = tx.query_row(
            "SELECT COALESCE(SUM(amount_paise), 0)
             FROM expense_payments
             WHERE expense_id = ?1 AND COALESCE(voided_at, '') = ''",
            params![expense_id],
            |r| r.get(0),
        )?;
        let new_bal = (total - new_paid).max(0);
        let new_status = if new_bal == 0 {
            "paid"
        } else if new_paid > 0 {
            "partial"
        } else {
            "unpaid"
        };
        tx.execute(
            "UPDATE expenses SET paid_amount_paise = ?1, balance_due_paise = ?2, status = ?3 WHERE id = ?4",
            params![new_paid, new_bal, new_status, expense_id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "EXPENSE_PAYMENT_VOID",
            "expense",
            &expense_id.to_string(),
            &format!("Voided expense payment #{} (Rs.{}): {}", req.payment_id, rs(amount_paise), reason),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        conn.query_row(
            "SELECT id, expense_date, category, description, amount_paise,
                    COALESCE(paid_amount_paise, amount_paise),
                    COALESCE(balance_due_paise, 0),
                    COALESCE(due_date, ''),
                    COALESCE(status, 'paid'),
                    payment_method, vendor, notes, created_by, created_at
             FROM expenses WHERE id = ?1",
            params![expense_id],
            Self::row_to_expense,
        )
        .map_err(Into::into)
    }

    pub fn void_sale_payment(
        &self,
        token: &str,
        req: VoidPaymentRequest,
    ) -> PosResult<SaleRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let reason = req.reason.trim().to_string();
        if reason.is_empty() {
            return Err(PosError::Validation("Void reason is required".into()));
        }
        let tx = conn.unchecked_transaction()?;
        let (sale_id, amount_paise, paid_at, kind, voided_at): (i64, i64, String, String, String) = tx
            .query_row(
                "SELECT sale_id, amount_paise, paid_at, COALESCE(kind, 'payment'), COALESCE(voided_at, '')
                 FROM sale_payments WHERE id = ?1",
                params![req.payment_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Customer payment not found".into()))?;
        if !voided_at.is_empty() {
            return Err(PosError::Conflict("Payment is already voided".into()));
        }
        if kind != "payment" {
            return Err(PosError::Conflict("Only payment entries can be voided".into()));
        }
        Self::ensure_day_open(&tx, &paid_at)?;
        let (inv_no, sale_status, grand_total, cur_paid, refunded_cash): (String, String, i64, i64, i64) = tx.query_row(
            "SELECT invoice_no, status, grand_total_paise, paid_amount_paise, refunded_cash_paise FROM sales WHERE id = ?1",
            params![sale_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        if sale_status != "completed" {
            return Err(PosError::Conflict(format!(
                "Cannot void a payment on a {} invoice",
                sale_status
            )));
        }
        let now = Self::now_str();
        tx.execute(
            "UPDATE sale_payments
             SET voided_at = ?1, void_reason = ?2, voided_by = ?3
             WHERE id = ?4",
            params![now, reason, admin.display_name, req.payment_id],
        )?;
        let new_paid = (cur_paid - amount_paise).max(0);
        let returned: i64 = tx.query_row(
            "SELECT COALESCE(SUM(refund_tax_reversal_paise), 0) FROM sale_returns WHERE sale_id = ?1",
            params![sale_id],
            |r| r.get(0),
        )?;
        let kept = new_paid - refunded_cash;
        let new_bal = (grand_total - returned - kept).max(0);
        let new_status = if new_bal == 0 {
            "paid"
        } else if kept > 0 {
            "partial"
        } else {
            "unpaid"
        };
        tx.execute(
            "UPDATE sales SET paid_amount_paise = ?1, balance_due_paise = ?2, payment_status = ?3 WHERE id = ?4",
            params![new_paid, new_bal, new_status, sale_id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "SALE_PAYMENT_VOID",
            "sale",
            &inv_no,
            &format!("Voided customer payment #{} (Rs.{}): {}", req.payment_id, rs(amount_paise), reason),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Self::fetch_sale_by_id(&conn, sale_id)
    }

    pub fn list_stock_purchase_payments(
        &self,
        token: &str,
        purchase_id: i64,
    ) -> PosResult<Vec<StockPurchasePaymentRecord>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT pp.id, pp.purchase_id, COALESCE(p.bill_no, ''), pp.amount_paise, pp.payment_method,
                    pp.paid_at, pp.notes, pp.created_by,
                    COALESCE(pp.voided_at, ''), COALESCE(pp.void_reason, ''), COALESCE(pp.voided_by, '')
             FROM stock_purchase_payments pp
             LEFT JOIN stock_purchases p ON p.id = pp.purchase_id
             WHERE pp.purchase_id = ?1 ORDER BY pp.paid_at DESC, pp.id DESC",
        )?;
        let rows = stmt.query_map(params![purchase_id], |r| {
            Ok(StockPurchasePaymentRecord {
                id: r.get(0)?,
                purchase_id: r.get(1)?,
                bill_no: r.get(2)?,
                amount_paise: r.get(3)?,
                payment_method: r.get(4)?,
                paid_at: r.get(5)?,
                notes: r.get(6)?,
                created_by: r.get(7)?,
                voided_at: r.get(8)?,
                void_reason: r.get(9)?,
                voided_by: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn record_supplier_payment(
        &self,
        token: &str,
        req: RecordSupplierPaymentRequest,
    ) -> PosResult<SupplierPaymentRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        Self::check_amount(req.amount_paise, "Payment amount")?;
        if req.amount_paise <= 0 {
            return Err(PosError::Validation("Payment amount must be greater than zero".into()));
        }
        let method = req.payment_method.trim().to_ascii_lowercase();
        let method = match method.as_str() {
            "cash" | "upi" | "card" | "bank" => method,
            "" => "cash".to_string(),
            _ => return Err(PosError::Validation("Payment method must be cash, upi, card, or bank".into())),
        };
        let now = Self::now_str();
        let today = Self::today_str();
        let paid_at = {
            let p = req.paid_at.trim();
            if p.is_empty() {
                today.clone()
            } else {
                p.to_string()
            }
        };
        if paid_at.len() < 10 {
            return Err(PosError::Validation("Payment date must be YYYY-MM-DD".into()));
        }
        let paid_day = &paid_at[..10];
        if paid_day > today.as_str() {
            return Err(PosError::Validation("Payment date cannot be in the future".into()));
        }
        let tx = conn.unchecked_transaction()?;
        let sup_name: String = tx
            .query_row(
                "SELECT name FROM suppliers WHERE id = ?1",
                params![req.supplier_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Supplier not found".into()))?;
        if !req.is_historical {
            Self::ensure_day_open(&tx, paid_day)?;
        }
        let is_hist_int = if req.is_historical { 1 } else { 0 };
        tx.execute(
            "INSERT INTO supplier_payments (supplier_id, amount_paise, payment_method, paid_at, notes, is_historical, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                req.supplier_id,
                req.amount_paise,
                method,
                paid_at,
                req.notes.trim(),
                is_hist_int,
                admin.username,
                now,
            ],
        )?;
        let pid = tx.last_insert_rowid();
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            if req.is_historical { "SUPPLIER_PREV_PAYMENT" } else { "SUPPLIER_PAYMENT" },
            "supplier",
            &req.supplier_id.to_string(),
            &format!(
                "Recorded {} payment of Rs.{} to {} ({})",
                if req.is_historical { "previous" } else { "direct" },
                rs(req.amount_paise),
                sup_name,
                method
            ),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(SupplierPaymentRecord {
            id: pid,
            supplier_id: req.supplier_id,
            amount_paise: req.amount_paise,
            payment_method: method,
            paid_at,
            notes: req.notes.trim().to_string(),
            is_historical: req.is_historical,
            created_by: admin.username,
            created_at: now,
            voided_at: String::new(),
            void_reason: String::new(),
            voided_by: String::new(),
        })
    }

    pub fn void_supplier_payment(
        &self,
        token: &str,
        req: VoidPaymentRequest,
    ) -> PosResult<()> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let now = Self::now_str();
        let reason = req.reason.trim().to_string();
        let reason = if reason.is_empty() { "Voided by admin".to_string() } else { reason };
        let tx = conn.unchecked_transaction()?;
        let (sup_id, amount, voided_at): (i64, i64, String) = tx
            .query_row(
                "SELECT supplier_id, amount_paise, COALESCE(voided_at, '')
                 FROM supplier_payments WHERE id = ?1",
                params![req.payment_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Supplier payment not found".into()))?;
        if !voided_at.is_empty() {
            return Err(PosError::Conflict("Payment is already voided".into()));
        }
        tx.execute(
            "UPDATE supplier_payments
             SET voided_at = ?1, void_reason = ?2, voided_by = ?3
             WHERE id = ?4",
            params![now, reason, admin.username, req.payment_id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "SUPPLIER_PAYMENT_VOID",
            "supplier",
            &sup_id.to_string(),
            &format!("Voided supplier payment #{} of Rs.{}: {}", req.payment_id, rs(amount), reason),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    pub fn get_supplier_detail(
        &self,
        token: &str,
        id: i64,
    ) -> PosResult<SupplierDetailRecord> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let supplier = conn
            .query_row(
                "SELECT s.id, s.name, s.phone, s.gstin, s.address, s.notes, s.created_at,
                        COALESCE(s.opening_balance_paise, 0),
                        COALESCE(s.opening_balance_date, ''),
                        COALESCE((SELECT SUM(sp.amount_paise) FROM supplier_payments sp
                                  WHERE sp.supplier_id = s.id AND COALESCE(sp.voided_at, '') = ''), 0),
                        COALESCE(SUM(CASE WHEN p.status != 'voided' THEN p.total_paise ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN p.status != 'voided' THEN p.balance_due_paise ELSE 0 END), 0),
                        COUNT(CASE WHEN p.status != 'voided' THEN p.id END),
                        (SELECT COUNT(*) FROM supplier_products sp WHERE sp.supplier_id = s.id)
                 FROM suppliers s
                 LEFT JOIN stock_purchases p ON p.supplier_id = s.id
                 WHERE s.id = ?1
                 GROUP BY s.id",
                params![id],
                |r| {
                    let opening_balance_paise: i64 = r.get(7)?;
                    let opening_balance_date: String = r.get(8)?;
                    let opening_paid_paise: i64 = r.get(9)?;
                    let bill_due_paise: i64 = r.get(11)?;
                    let opening_due_paise = opening_balance_paise - opening_paid_paise;
                    Ok(SupplierRecord {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        phone: r.get(2)?,
                        gstin: r.get(3)?,
                        address: r.get(4)?,
                        notes: r.get(5)?,
                        created_at: r.get(6)?,
                        opening_balance_paise,
                        opening_balance_date,
                        opening_paid_paise,
                        opening_due_paise,
                        total_billed_paise: r.get(10)?,
                        total_due_paise: bill_due_paise + opening_due_paise,
                        bill_count: r.get(12)?,
                        product_count: r.get(13)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Supplier not found".into()))?;

        let mut pstmt = conn.prepare(
            "SELECT sp.supplier_id, s.name, sp.product_id, pr.sku, pr.name, pr.category, pr.unit,
                    pr.stock_qty, sp.last_cost_paise, sp.supplier_sku, sp.updated_at
             FROM supplier_products sp
             JOIN suppliers s ON s.id = sp.supplier_id
             JOIN products pr ON pr.id = sp.product_id
             WHERE sp.supplier_id = ?1
             ORDER BY LOWER(pr.name) ASC",
        )?;
        let products = pstmt
            .query_map(params![id], |r| {
                Ok(SupplierProductRecord {
                    supplier_id: r.get(0)?,
                    supplier_name: r.get(1)?,
                    product_id: r.get(2)?,
                    sku: r.get(3)?,
                    name: r.get(4)?,
                    category: r.get(5)?,
                    unit: r.get(6)?,
                    current_stock_qty: r.get(7)?,
                    last_cost_paise: r.get(8)?,
                    supplier_sku: r.get(9)?,
                    updated_at: r.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut bstmt = conn.prepare(
            "SELECT p.id, p.bill_no, p.purchase_date, p.due_date, p.supplier_id, p.supplier_name,
                    p.supplier_phone, p.supplier_gstin, p.supplier_address, p.total_paise,
                    p.paid_amount_paise, p.balance_due_paise, p.status, p.payment_method,
                    p.notes, p.created_by, p.created_at,
                    (SELECT COUNT(*) FROM stock_purchase_items i WHERE i.purchase_id = p.id),
                    COALESCE(p.voided_at, ''), COALESCE(p.void_reason, ''), COALESCE(p.voided_by, ''),
                    p.extra_expense_paise, p.extra_expense_note, p.round_off_paise,
                    p.gst_mode, p.gst_rate_bps, p.gst_paise
             FROM stock_purchases p
             WHERE p.supplier_id = ?1
             ORDER BY p.purchase_date DESC, p.id DESC LIMIT 200",
        )?;
        let purchases = bstmt
            .query_map(params![id], |r| {
                Ok(StockPurchaseRecord {
                    id: r.get(0)?,
                    bill_no: r.get(1)?,
                    purchase_date: r.get(2)?,
                    due_date: r.get(3)?,
                    supplier_id: r.get(4)?,
                    supplier_name: r.get(5)?,
                    supplier_phone: r.get(6)?,
                    supplier_gstin: r.get(7)?,
                    supplier_address: r.get(8)?,
                    total_paise: r.get(9)?,
                    paid_amount_paise: r.get(10)?,
                    balance_due_paise: r.get(11)?,
                    status: r.get(12)?,
                    payment_method: r.get(13)?,
                    notes: r.get(14)?,
                    created_by: r.get(15)?,
                    created_at: r.get(16)?,
                    item_count: r.get(17)?,
                    voided_at: r.get(18)?,
                    void_reason: r.get(19)?,
                    voided_by: r.get(20)?,
                    extra_expense_paise: r.get(21)?,
                    extra_expense_note: r.get(22)?,
                    extra_expenses: Vec::new(),
                    round_off_paise: r.get(23)?,
                    gst_mode: r.get(24)?,
                    gst_rate_bps: r.get(25)?,
                    gst_paise: r.get(26)?,
                    items: Vec::new(),
                    payments: Vec::new(),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut paystmt = conn.prepare(
            "SELECT pp.id, pp.purchase_id, COALESCE(p.bill_no, ''), pp.amount_paise, pp.payment_method,
                    pp.paid_at, pp.notes, pp.created_by,
                    COALESCE(pp.voided_at, ''), COALESCE(pp.void_reason, ''), COALESCE(pp.voided_by, '')
             FROM stock_purchase_payments pp
             JOIN stock_purchases p ON p.id = pp.purchase_id
             WHERE p.supplier_id = ?1
             ORDER BY pp.paid_at DESC, pp.id DESC LIMIT 200",
        )?;
        let payments = paystmt
            .query_map(params![id], |r| {
                Ok(StockPurchasePaymentRecord {
                    id: r.get(0)?,
                    purchase_id: r.get(1)?,
                    bill_no: r.get(2)?,
                    amount_paise: r.get(3)?,
                    payment_method: r.get(4)?,
                    paid_at: r.get(5)?,
                    notes: r.get(6)?,
                    created_by: r.get(7)?,
                    voided_at: r.get(8)?,
                    void_reason: r.get(9)?,
                    voided_by: r.get(10)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut dpaystmt = conn.prepare(
            "SELECT id, supplier_id, amount_paise, payment_method, paid_at, notes,
                    COALESCE(is_historical, 0), created_by, created_at,
                    COALESCE(voided_at, ''), COALESCE(void_reason, ''), COALESCE(voided_by, '')
             FROM supplier_payments
             WHERE supplier_id = ?1
             ORDER BY paid_at DESC, id DESC LIMIT 200",
        )?;
        let direct_payments = dpaystmt
            .query_map(params![id], |r| {
                let ih: i64 = r.get(6)?;
                Ok(SupplierPaymentRecord {
                    id: r.get(0)?,
                    supplier_id: r.get(1)?,
                    amount_paise: r.get(2)?,
                    payment_method: r.get(3)?,
                    paid_at: r.get(4)?,
                    notes: r.get(5)?,
                    is_historical: ih != 0,
                    created_by: r.get(7)?,
                    created_at: r.get(8)?,
                    voided_at: r.get(9)?,
                    void_reason: r.get(10)?,
                    voided_by: r.get(11)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(SupplierDetailRecord {
            supplier,
            products,
            purchases,
            payments,
            direct_payments,
        })
    }

    pub fn link_supplier_product(
        &self,
        token: &str,
        req: LinkSupplierProductRequest,
    ) -> PosResult<SupplierProductRecord> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        Self::check_amount(req.last_cost_paise, "Cost price")?;
        if req.last_cost_paise < 0 {
            return Err(PosError::Validation("Cost price cannot be negative".into()));
        }
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        let sname: String = tx
            .query_row("SELECT name FROM suppliers WHERE id = ?1", params![req.supplier_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| PosError::NotFound("Supplier not found".into()))?;
        let (sku, pname, cat, unit, stock_qty, default_cost): (String, String, String, String, f64, i64) = tx
            .query_row(
                "SELECT sku, name, category, unit, stock_qty, cost_paise FROM products WHERE id = ?1",
                params![req.product_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Product not found".into()))?;
        let cost = if req.last_cost_paise > 0 { req.last_cost_paise } else { default_cost };
        tx.execute(
            "INSERT INTO supplier_products (supplier_id, product_id, last_cost_paise, supplier_sku, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(supplier_id, product_id) DO UPDATE SET
               last_cost_paise = excluded.last_cost_paise,
               supplier_sku = excluded.supplier_sku,
               updated_at = excluded.updated_at",
            params![req.supplier_id, req.product_id, cost, req.supplier_sku.trim(), now],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "SUPPLIER_LINK_PRODUCT",
            "supplier",
            &req.supplier_id.to_string(),
            &format!("Linked {} to supplier {}", sku, sname),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(SupplierProductRecord {
            supplier_id: req.supplier_id,
            supplier_name: sname,
            product_id: req.product_id,
            sku,
            name: pname,
            category: cat,
            unit,
            current_stock_qty: stock_qty,
            last_cost_paise: cost,
            supplier_sku: req.supplier_sku.trim().to_string(),
            updated_at: now,
        })
    }

    pub fn unlink_supplier_product(
        &self,
        token: &str,
        supplier_id: i64,
        product_id: i64,
    ) -> PosResult<()> {
        let mut conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "DELETE FROM supplier_products WHERE supplier_id = ?1 AND product_id = ?2",
            params![supplier_id, product_id],
        )?;
        Self::log_activity(
            &tx,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "SUPPLIER_UNLINK_PRODUCT",
            "supplier",
            &supplier_id.to_string(),
            &format!("Unlinked product #{} from supplier #{}", product_id, supplier_id),
        );
        tx.commit()?;
        self.persist_or_reload(&mut conn)?;
        Ok(())
    }

    pub fn list_product_suppliers(
        &self,
        token: &str,
        product_id: i64,
    ) -> PosResult<Vec<SupplierProductRecord>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT sp.supplier_id, s.name, sp.product_id, pr.sku, pr.name, pr.category, pr.unit,
                    pr.stock_qty, sp.last_cost_paise, sp.supplier_sku, sp.updated_at
             FROM supplier_products sp
             JOIN suppliers s ON s.id = sp.supplier_id
             JOIN products pr ON pr.id = sp.product_id
             WHERE sp.product_id = ?1
             ORDER BY LOWER(s.name) ASC",
        )?;
        let rows = stmt.query_map(params![product_id], |r| {
            Ok(SupplierProductRecord {
                supplier_id: r.get(0)?,
                supplier_name: r.get(1)?,
                product_id: r.get(2)?,
                sku: r.get(3)?,
                name: r.get(4)?,
                category: r.get(5)?,
                unit: r.get(6)?,
                current_stock_qty: r.get(7)?,
                last_cost_paise: r.get(8)?,
                supplier_sku: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn price_history_starts_with_the_edits_in_the_activity_log() {
        let svc = PosService::open_in_memory_demo().unwrap();
        let t = svc.login("admin", "admin123").unwrap().token;
        let pid = svc.list_products(&t, None, None, false, false).unwrap()[0].id;
        {
            let conn = svc.lock();
            conn.execute_batch("DROP TABLE product_price_changes; DELETE FROM activity_logs").unwrap();
            let uid: i64 = conn.query_row("SELECT id FROM users WHERE username = 'admin'", [], |r| r.get(0)).unwrap();
            for (id, details) in [
                (pid, "Updated product 'Rice price=Rs.9 cost=Rs.1' (S) price=Rs.1200.50 -> Rs.1,25,000.00 cost=Rs.10.00 -> Rs.10.00 gst=5% -> 5%"),
                (pid, "Updated product 'Rice' (S) price=Rs.5.00 -> Rs.5.00 cost=Rs.10.00 -> Rs.10.00 gst=5% -> 12%"),
                (pid, "Updated product 'Rice' (S)"),
                (pid, "Updated product 'Rice' (S) price=Rs.x -> Rs.5.00 cost=Rs.10.00 -> Rs.10.00 gst=5% -> 5%"),
                (999_999, "Updated product 'Gone' (S) price=Rs.1.00 -> Rs.2.00 cost=Rs.1.00 -> Rs.1.00 gst=5% -> 5%"),
                (pid, "Updated product 'Rice' (S) price=Rs.5.00 -> Rs.5.00 cost=Rs.0.05 -> Rs.7.00 gst=5% -> 5%"),
            ] {
                conn.execute(
                    "INSERT INTO activity_logs (user_id, username, role, action, entity_type, entity_id, details, created_at)
                     VALUES (?1, 'admin', 'admin', 'PRODUCT_UPDATE', 'product', ?2, ?3, '2026-12-01 10:00:00')",
                    params![uid, id.to_string(), details],
                )
                .unwrap();
            }
            crate::db::start_price_history(&conn).unwrap();
            crate::db::start_price_history(&conn).unwrap(); // once only
        }
        let got: Vec<_> = svc
            .list_price_changes(&t, PriceChangeFilter { limit: 10, ..Default::default() })
            .unwrap()
            .into_iter()
            .map(|c| (c.old_price_paise.unwrap(), c.new_price_paise, c.old_cost_paise.unwrap(), c.new_cost_paise, c.created_at))
            .collect();
        let at = || "2026-12-01 10:00:00".to_string();
        assert_eq!(got, [(500, 500, 5, 700, at()), (120_050, 12_500_000, 1000, 1000, at())]);
    }

    #[test]
    fn amounts_in_messages_have_indian_commas() {
        for (paise, text) in [(0, "0.00"), (5, "0.05"), (99_999, "999.99"), (100_000, "1,000.00"), (1_234_567, "12,345.67"),
            (12_345_678, "1,23,456.78"), (1_000_000_000_000, "10,00,00,00,000.00"), (-250_000, "-2,500.00")] {
            assert_eq!(rs(paise), text);
        }
    }

    fn cash_bill(svc: &PosService, t: &str, items: serde_json::Value) -> SaleRecord {
        let req = serde_json::json!({"items": items, "payment_method": "cash", "tendered_paise": 90_000_000});
        svc.checkout(t, serde_json::from_value(req).unwrap()).unwrap()
    }

    fn costs(svc: &PosService, sale_id: i64) -> Vec<Option<i64>> {
        let conn = svc.lock();
        let mut stmt = conn.prepare("SELECT cost_paise FROM sale_items WHERE sale_id = ?1 ORDER BY id").unwrap();
        let rows = stmt.query_map([sale_id], |r| r.get(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    }

    #[test]
    fn cost_at_sale_time_is_kept() {
        let svc = PosService::open_in_memory_demo().unwrap();
        let t = svc.login("admin", "admin123").unwrap().token;
        let ps = svc.list_products(&t, None, None, false, false).unwrap();
        let (a, b) = (&ps[0], &ps[1]);
        let sale = cash_bill(&svc, &t, serde_json::json!([{"product_id": a.id, "qty": 1.0}]));
        assert_eq!(costs(&svc, sale.id), [Some(a.cost_paise)]);

        svc.lock().execute("UPDATE products SET cost_paise = cost_paise + 500", []).unwrap();
        let edit = |id: i64| {
            let req = serde_json::json!({"id": id, "payment_method": "cash", "tendered_paise": 90_000_000,
                "items": [{"product_id": a.id, "qty": 2.0}, {"product_id": b.id, "qty": 1.0}]});
            svc.update_sale(&t, serde_json::from_value(req).unwrap()).unwrap();
            costs(&svc, id)
        };
        assert_eq!(edit(sale.id), [Some(a.cost_paise), Some(b.cost_paise + 500)]);
        svc.lock().execute("UPDATE sale_items SET cost_paise = NULL", []).unwrap();
        assert_eq!(edit(sale.id), [None, None], "an unknown cost is not guessed");
    }

    #[test]
    fn old_data_file_is_upgraded_without_loss() {
        let dir = std::env::temp_dir().join(format!("tilvo_upgrade_{}", crate::security::try_random_hex(6).unwrap()));
        let path = dir.join("pos.db.enc");
        let (sale_id, pid);
        {
            let svc = PosService::open_with_mode(&path, true).unwrap();
            assert!(svc.upgraded_from_copy().is_none(), "a new shop has nothing to upgrade");
            let t = svc.login("admin", "admin123").unwrap().token;
            pid = svc.list_products(&t, None, None, false, false).unwrap()[0].id;
            sale_id = cash_bill(&svc, &t, serde_json::json!([{"product_id": pid, "qty": 1.0}])).id;
            let conn = svc.lock();
            conn.execute_batch(
                "ALTER TABLE sale_items DROP COLUMN cost_paise;
                 DROP INDEX idx_sales_voided;
                 CREATE INDEX idx_sales_status ON sales(status);
                 UPDATE products SET category_id = (SELECT MAX(id) FROM categories);",
            )
            .unwrap();
            svc.persist(&conn).unwrap();
        }
        let old_bytes = std::fs::read(&path).unwrap();
        {
            let svc = PosService::open_with_mode(&path, true).unwrap();
            let copy = svc.upgraded_from_copy().unwrap();
            assert_eq!(std::fs::read(&copy).unwrap(), old_bytes, "the old file is kept as it was");
            let t = svc.login("admin", "admin123").unwrap().token;
            assert_eq!(svc.list_sales(&t, None, None, None, 10).unwrap().len(), 1);
            assert_eq!(costs(&svc, sale_id), [None]);
            let bad_links: i64 = svc
                .lock()
                .query_row(
                    "SELECT COUNT(*) FROM products p LEFT JOIN categories c ON c.id = p.category_id
                     WHERE c.name IS NULL OR c.name != p.category",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(bad_links, 0);
            cash_bill(&svc, &t, serde_json::json!([{"product_id": pid, "qty": 1.0}]));
        }
        let svc = PosService::open_with_mode(&path, true).unwrap();
        assert!(svc.upgraded_from_copy().is_none(), "upgraded once only");
        assert_eq!(std::fs::read(crypto::before_upgrade_path(&path)).unwrap(), old_bytes);
        drop(svc);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn database_refuses_impossible_amounts() {
        let svc = PosService::open_in_memory_demo().unwrap();
        let conn = svc.lock();
        for sql in [
            "UPDATE products SET cost_paise = -1",
            "INSERT INTO sale_payments (sale_id, amount_paise, payment_method, paid_at, created_at) VALUES (1, 0, 'cash', '', '')",
            "INSERT INTO sale_items (sale_id, sku, name, qty, unit_price_paise, taxable_paise, total_paise) VALUES (1, '', '', 0, 1, 1, 1)",
        ] {
            let err = conn.execute(sql, []).unwrap_err().to_string();
            assert!(err.contains("above zero") || err.contains("negative"), "{}", err);
        }
    }

    #[test]
    fn end_to_end_auth_checkout_hold_refund_csv_report() {
        let svc = PosService::open_in_memory_demo().unwrap();

        // Login as cashier and verify RBAC blocks admin actions
        let cashier = svc.login("cashier", "cashier123").unwrap();
        assert_eq!(cashier.user.role, UserRole::Cashier);
        assert!(svc.list_users(&cashier.token).is_err());

        // Login as admin
        let admin = svc.login("admin", "admin123").unwrap();
        assert_eq!(admin.user.role, UserRole::Admin);

        let products = svc.list_products(&admin.token, None, None, false, false).unwrap();
        assert!(products.len() >= 18);
        let p0 = &products[0];
        let initial_stock = p0.stock_qty;

        // Hold bill
        let held = svc
            .hold_bill(
                &cashier.token,
                HoldBillRequest {
                    label: "Counter 1 Hold".into(),
                    customer_id: None,
                    items: vec![CartLineInput {
                        product_id: p0.id,
                        qty: 2.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    }],
                    discount_type: DiscountType::None,
                    discount_value: 0.0,
                    supply_type: SupplyType::Intra,
                    tax_inclusive: None,
                    no_gst: false,
                    round_off: None,
                    notes: "Waiting for wallet".into(),
                },
            )
            .unwrap();
        assert_eq!(svc.list_held_bills(&cashier.token).unwrap().len(), 1);

        // Resume & checkout
        let sale = svc
            .checkout(
                &cashier.token,
                CheckoutRequest {
                    items: held.items.clone(),
                    customer_id: Some(1),
                    supply_type: SupplyType::Intra,
                    discount_type: DiscountType::Percent,
                    discount_value: 5.0,
                    tax_inclusive: Some(true),
                    no_gst: false,
                    round_off: None,
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 200_000,
                    notes: "Test bill".into(),
                    held_bill_id: Some(held.id),
                        invoice_date: None,
                    client_request_id: None,
                },
            )
            .unwrap();
        assert_eq!(svc.list_held_bills(&cashier.token).unwrap().len(), 0);
        assert_eq!(sale.status, "completed");
        assert!(sale.change_paise > 0);

        let after_sale = svc.list_products(&admin.token, Some(&p0.sku), None, false, false).unwrap();
        assert!((after_sale[0].stock_qty - (initial_stock - 2.0)).abs() < 1e-6);

        // Daily report reflects sale
        let rep = svc.get_sales_report(&admin.token, None, None).unwrap();
        assert_eq!(rep.bill_count, 1);
        assert_eq!(rep.gross_sales_paise, sale.grand_total_paise);

        // Cashier cannot refund; admin requires valid password when enabled
        assert!(svc.refund_sale(&cashier.token, sale.id, "oops", Some("cashier123")).is_err());
        assert!(svc.refund_sale(&admin.token, sale.id, "Returned", None).is_err());
        assert!(svc.refund_sale(&admin.token, sale.id, "Returned", Some("wrongpw")).is_err());
        let refunded = svc
            .refund_sale(&admin.token, sale.id, "Returned", Some("admin123"))
            .unwrap();
        assert_eq!(refunded.status, "refunded");
        let after_refund = svc.list_products(&admin.token, Some(&p0.sku), None, false, false).unwrap();
        assert!((after_refund[0].stock_qty - initial_stock).abs() < 1e-6);

        // CSV export & import roundtrip
        let csv_data = svc.export_products_csv(&admin.token).unwrap();
        assert!(csv_data.contains("GRC-001"));
        let import_res = svc
            .import_products_csv(
                &admin.token,
                "sku,barcode,name,category,hsn_code,unit,price_inr,cost_inr,gst_percent,stock_qty,low_stock_threshold,active\nNEW-99,8999999999999,Test Tea Box,Beverages,0902,box,150.00,110.00,5,12,3,1\n",
            )
            .unwrap();
        assert_eq!(import_res.inserted, 1);
    }

    #[test]
    fn cashier_one_hour_edit_and_stock_guard() {
        let svc = PosService::open_in_memory_demo().unwrap();
        let cashier = svc.login("cashier", "cashier123").unwrap();
        let admin = svc.login("admin", "admin123").unwrap();
        let prod = svc.list_products(&cashier.token, None, None, false, false).unwrap()[0].clone();
        let start_stock = prod.stock_qty;

        // Cashier cannot update stock directly
        assert!(svc
            .adjust_stock(
                &cashier.token,
                StockAdjustmentRequest {
                    product_id: prod.id,
                    delta_qty: 10.0,
                    reason: "hack".into(),
                    ref_no: String::new(),
                },
            )
            .is_err());

        // Cashier places a bill for qty 2
        let sale = svc
            .checkout(
                &cashier.token,
                CheckoutRequest {
                    items: vec![CartLineInput {
                        product_id: prod.id,
                        qty: 2.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    }],
                    customer_id: None,
                    supply_type: SupplyType::Intra,
                    discount_type: DiscountType::None,
                    discount_value: 0.0,
                    tax_inclusive: Some(true),
                    no_gst: false,
                    round_off: None,
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 500_000,
                    notes: String::new(),
                    held_bill_id: None,
                    invoice_date: None,
                    client_request_id: None,
                },
            )
            .unwrap();

        // Cashier CAN view & edit own bill within 1 hour (qty 2 -> 3)
        let edited = svc
            .update_sale(
                &cashier.token,
                UpdateSaleRequest {
                    id: sale.id,
                    items: vec![CartLineInput {
                        product_id: prod.id,
                        qty: 3.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    }],
                    customer_id: None,
                    supply_type: SupplyType::Intra,
                    discount_type: DiscountType::None,
                    discount_value: 0.0,
                    tax_inclusive: Some(true),
                    no_gst: false,
                    round_off: None,
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 500_000,
                    notes: "Qty corrected".into(),
                },
            )
            .unwrap();
        assert_eq!(edited.items[0].qty, 3.0);
        let after_edit = svc.list_products(&admin.token, Some(&prod.sku), None, false, false).unwrap();
        assert!((after_edit[0].stock_qty - (start_stock - 3.0)).abs() < 1e-6);

        // Age the bill by 2 hours -> cashier can NO LONGER view or edit it, admin still can
        {
            let conn = svc.lock();
            let old_ts = (Local::now().naive_local() - chrono::Duration::hours(2))
                .format("%Y-%m-%d %H:%M:%S")
                .to_string();
            conn.execute("UPDATE sales SET created_at = ?1 WHERE id = ?2", params![old_ts, sale.id])
                .unwrap();
        }
        assert!(svc.get_sale(&cashier.token, sale.id).is_err());
        assert!(svc.list_sales(&cashier.token, None, None, None, 50).unwrap().is_empty());
        assert!(svc
            .update_sale(
                &cashier.token,
                UpdateSaleRequest {
                    id: sale.id,
                    items: vec![CartLineInput {
                        product_id: prod.id,
                        qty: 1.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    }],
                    customer_id: None,
                    supply_type: SupplyType::Intra,
                    discount_type: DiscountType::None,
                    discount_value: 0.0,
                    tax_inclusive: Some(true),
                    no_gst: false,
                    round_off: None,
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 500_000,
                    notes: String::new(),
                },
            )
            .is_err());
        assert!(svc.get_sale(&admin.token, sale.id).is_ok());
    }

    struct TempShop(PathBuf);
    impl TempShop {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("tilvo_safety_{}", crate::security::random_hex(6)));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn db(&self) -> PathBuf {
            self.0.join("retail_pos.db.enc")
        }
        fn open(&self) -> PosService {
            PosService::open_with_mode(self.db(), true).unwrap()
        }
    }
    impl Drop for TempShop {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn add_note(svc: &PosService, token: &str, name: &str) -> PosResult<()> {
        svc.upsert_category(token, UpsertCategoryRequest { id: None, name: name.into() }).map(|_| ())
    }
    fn has_note(svc: &PosService, token: &str, name: &str) -> bool {
        svc.list_category_records(token).unwrap().iter().any(|c| c.name == name)
    }

    #[test]
    fn unsaved_change_never_survives_when_disk_is_unavailable() {
        let shop = TempShop::new();
        let svc = shop.open();
        let admin = svc.login("admin", "admin123").unwrap();
        add_note(&svc, &admin.token, "Saved").unwrap();

        // The disk goes away: the file can be neither replaced nor read back.
        let away = shop.0.join("away");
        std::fs::rename(shop.db(), &away).unwrap();
        std::fs::create_dir(shop.db()).unwrap();
        assert!(add_note(&svc, &admin.token, "Unsaved").is_err());
        let err = svc.list_category_records(&admin.token).err().unwrap();
        assert!(!matches!(err, PosError::Unauthorized), "must not sign the user out");
        assert!(svc.run_scheduled_backup_if_due().is_err() || !shop.0.join("backups").exists());

        // It comes back: work continues from the last saved state without a restart.
        std::fs::remove_dir(shop.db()).unwrap();
        std::fs::rename(&away, shop.db()).unwrap();
        assert!(has_note(&svc, &admin.token, "Saved"));
        assert!(!has_note(&svc, &admin.token, "Unsaved"));
        add_note(&svc, &admin.token, "Later").unwrap();
        drop(svc);
        let svc = shop.open();
        let admin = svc.login("admin", "admin123").unwrap();
        assert!(has_note(&svc, &admin.token, "Later") && !has_note(&svc, &admin.token, "Unsaved"));
    }

    #[test]
    fn crash_between_commit_and_save_goes_back_to_saved_state() {
        let shop = TempShop::new();
        let svc = shop.open();
        let admin = svc.login("admin", "admin123").unwrap();
        let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let conn = svc.lock();
            conn.execute("INSERT INTO categories (name, created_at) VALUES ('Phantom', '')", []).unwrap();
            panic!("simulated crash");
        }));
        assert!(crashed.is_err());
        assert!(!has_note(&svc, &admin.token, "Phantom"));
        assert!(!svc.conn.is_poisoned());
        add_note(&svc, &admin.token, "After").unwrap();
    }

    #[test]
    fn data_file_opens_only_once_at_a_time() {
        let shop = TempShop::new();
        let first = shop.open();
        assert!(matches!(PosService::open_with_mode(shop.db(), true), Err(PosError::Conflict(_))));
        drop(first);
        shop.open();
    }

    #[test]
    fn damaged_or_missing_file_is_recovered_only_on_request() {
        let shop = TempShop::new();
        {
            let svc = shop.open();
            let admin = svc.login("admin", "admin123").unwrap();
            add_note(&svc, &admin.token, "Old").unwrap();
            add_note(&svc, &admin.token, "Newest").unwrap();
        }
        std::fs::write(shop.db(), b"garbage").unwrap();
        assert!(matches!(PosService::open_with_mode(shop.db(), true), Err(PosError::DataFileDamaged(_))));
        assert_eq!(std::fs::read(shop.db()).unwrap(), b"garbage", "opening must not touch it");

        let copy = PosService::find_recovery_copy(shop.db()).unwrap();
        let kept = PosService::recover_from_copy(shop.db(), &copy).unwrap().unwrap();
        assert_eq!(std::fs::read(kept).unwrap(), b"garbage");
        {
            let svc = shop.open();
            let admin = svc.login("admin", "admin123").unwrap();
            assert!(has_note(&svc, &admin.token, "Old"));
        }

        std::fs::remove_file(shop.db()).unwrap();
        assert!(matches!(PosService::open_with_mode(shop.db(), true), Err(PosError::DataFileDamaged(_))));
        assert!(!shop.db().exists(), "must not start an empty shop");
        assert!(PosService::find_recovery_copy(shop.db()).is_some());

        // With the key gone too, nothing is readable and no new key may be made.
        let key = crypto::key_file_path(&shop.db());
        std::fs::remove_file(&key).unwrap();
        assert!(PosService::open_with_mode(shop.db(), true).is_err());
        assert!(PosService::find_recovery_copy(shop.db()).is_none());
        assert!(!key.exists());
    }

    fn categories_in(path: &Path, key: &[u8; crypto::KEY_LEN], on_damage: Damage) -> PosResult<Vec<String>> {
        let conn = ramdb::connect(datafile::load(key, path, None, on_damage)?.store)?;
        let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        assert_eq!(check, "ok");
        let mut stmt = conn.prepare("SELECT name FROM categories WHERE name LIKE 'Save%' ORDER BY id")?;
        let names = stmt.query_map([], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
        Ok(names)
    }

    #[test]
    fn power_cut_during_a_save_loses_only_that_save() {
        let shop = TempShop::new();
        let svc = shop.open();
        let t = svc.login("admin", "admin123").unwrap().token;
        add_note(&svc, &t, "Save 1").unwrap();
        let before = std::fs::read(shop.db()).unwrap();
        add_note(&svc, &t, "Save 2").unwrap();
        let after = std::fs::read(shop.db()).unwrap();
        drop(svc);
        assert_eq!(after[..before.len()], before[..], "a save only adds to the file");
        let key = crypto::load_existing_key(&shop.db()).unwrap();
        let file = shop.0.join("cut");
        let open = |bytes: &[u8]| {
            std::fs::write(&file, bytes).unwrap();
            categories_in(&file, &key, Damage::Refuse)
        };
        assert_eq!(open(&after).unwrap(), ["Save 1", "Save 2"]);

        let added = after.len() - before.len();
        let cuts = (0..added).step_by(977).chain([1, 47, 48, 49, added - 17, added - 1]);
        for cut in cuts {
            let at = before.len() + cut;
            // The rest was never written, or the file got its new length but not its contents.
            assert_eq!(open(&after[..at]).unwrap(), ["Save 1"], "cut at {}", cut);
            let mut hole = after.clone();
            hole[(at / 512 * 512).max(before.len())..].fill(0);
            assert_eq!(open(&hole).unwrap(), ["Save 1"], "zeros from {}", cut);
        }
        // One part in the middle did not reach the disk.
        let sector = (before.len() / 512 + 3) * 512;
        let mut hole = after.clone();
        hole[sector..sector + 512].fill(0);
        assert_eq!(open(&hole).unwrap(), ["Save 1"]);
    }

    #[test]
    fn damage_is_reported_and_everything_before_it_can_be_recovered() {
        let shop = TempShop::new();
        let svc = shop.open();
        let t = svc.login("admin", "admin123").unwrap().token;
        add_note(&svc, &t, "Save 1").unwrap();
        let one = std::fs::metadata(shop.db()).unwrap().len() as usize;
        add_note(&svc, &t, "Save 2").unwrap();
        let two = std::fs::metadata(shop.db()).unwrap().len() as usize;
        add_note(&svc, &t, "Save 3").unwrap();
        drop(svc);
        let good = std::fs::read(shop.db()).unwrap();
        let refused = |bytes: &[u8]| {
            std::fs::write(shop.db(), bytes).unwrap();
            matches!(PosService::open_with_mode(shop.db(), true), Err(PosError::DataFileDamaged(_)))
        };
        for at in [40, 300, one + 1, one + 4, one + 10, one + 24, one + 30, one + 45, one + 90, two - 1, two + 60, good.len() - 1] {
            let mut bad = good.clone();
            bad[at] ^= 1;
            assert!(refused(&bad), "one wrong bit at {}", at);
        }
        // Zeros count as an unfinished save only at the very end.
        let mut bad = good.clone();
        let sector = (one / 512 + 2) * 512;
        bad[sector..sector + 512].fill(0);
        assert!(refused(&bad));
        // A save taken out of the middle, and two saves swapped.
        assert!(refused(&[&good[..one], &good[two..]].concat()));
        assert!(refused(&[&good[..one], &good[two..], &good[one..two]].concat()));

        let mut bad = good.clone();
        bad[two + 100] ^= 1;
        assert!(refused(&bad));
        // The second copy has everything.
        let second = crypto::previous_copy_path(&shop.db());
        assert_eq!(PosService::find_recovery_copy(shop.db()).unwrap().path, second);
        let key = crypto::load_existing_key(&shop.db()).unwrap();
        assert_eq!(categories_in(&second, &key, Damage::Refuse).unwrap().len(), 3);
        // Without it, the readable part of the live file is used.
        std::fs::remove_file(&second).unwrap();
        let copy = PosService::find_recovery_copy(shop.db()).unwrap();
        assert!(copy.from_live_file);
        let kept = PosService::recover_from_copy(shop.db(), &copy).unwrap().unwrap();
        assert_eq!(std::fs::read(kept).unwrap(), bad);
        let svc = shop.open();
        let t = svc.login("admin", "admin123").unwrap().token;
        assert!(has_note(&svc, &t, "Save 1") && has_note(&svc, &t, "Save 2") && !has_note(&svc, &t, "Save 3"));
    }

    #[test]
    fn random_changes_read_back_exactly() {
        let shop = TempShop::new();
        let mut svc = shop.open();
        let dump = |conn: &Connection| -> Vec<(i64, String)> {
            let mut stmt = conn.prepare("SELECT id, name || cost || note FROM probe ORDER BY id").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        svc.lock()
            .execute_batch("CREATE TABLE probe (id INTEGER PRIMARY KEY, name TEXT, cost INTEGER, note TEXT); CREATE INDEX probe_name ON probe(name);")
            .unwrap();
        let mut seed = 7u64;
        let mut rnd = |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for round in 0..80 {
            {
                let mut conn = svc.lock();
                match rnd(6) {
                    0 | 1 => {
                        conn.execute(
                            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
                             INSERT INTO probe (name, cost, note) SELECT hex(randomblob(9)), i, hex(randomblob(?2)) FROM n",
                            params![1 + rnd(400) as i64, rnd(900) as i64],
                        )
                        .unwrap();
                    }
                    2 => {
                        conn.execute("DELETE FROM probe WHERE id % ?1 = 0", [2 + rnd(5) as i64]).unwrap();
                    }
                    3 => {
                        conn.execute("UPDATE probe SET note = hex(randomblob(20)), cost = cost + 1 WHERE id % 9 = ?1", [rnd(9) as i64]).unwrap();
                    }
                    // Makes the database smaller.
                    4 => conn.execute_batch("DELETE FROM probe WHERE id % 3 > 0; VACUUM;").unwrap(),
                    _ => {
                        let tx = conn.unchecked_transaction().unwrap();
                        tx.execute("UPDATE probe SET name = 'gone', note = hex(randomblob(700))", []).unwrap();
                        tx.rollback().unwrap();
                    }
                }
                svc.persist_or_reload(&mut conn).unwrap();
            }
            let now = dump(&svc.lock());
            if round % 8 == 0 {
                svc.reload_from_disk(&mut svc.lock());
                assert_eq!(dump(&svc.lock()), now);
            }
            if round % 20 == 0 {
                drop(svc);
                svc = shop.open();
                assert_eq!(dump(&svc.lock()), now);
            }
            let check: String = svc.lock().query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
            assert_eq!(check, "ok");
        }
    }

    #[test]
    fn saving_copes_with_what_it_finds_on_the_disk() {
        let shop = TempShop::new();
        let svc = shop.open();
        let t = svc.login("admin", "admin123").unwrap().token;
        add_note(&svc, &t, "Save 1").unwrap();
        let key = crypto::load_existing_key(&shop.db()).unwrap();

        // Left over from a save that failed half-way.
        let mut f = std::fs::OpenOptions::new().append(true).open(shop.db()).unwrap();
        std::io::Write::write_all(&mut f, &[9u8; 5000]).unwrap();
        drop(f);
        add_note(&svc, &t, "Save 2").unwrap();
        assert_eq!(categories_in(&shop.db(), &key, Damage::Refuse).unwrap(), ["Save 1", "Save 2"]);

        // The file was removed, or replaced by an older one, while the app was running.
        std::fs::remove_file(shop.db()).unwrap();
        add_note(&svc, &t, "Save 3").unwrap();
        assert_eq!(categories_in(&shop.db(), &key, Damage::Refuse).unwrap().len(), 3);
        let store = datafile::load(&key, &shop.db(), None, Damage::Refuse).unwrap().store;
        datafile::write_whole(&key, &shop.db(), &store).unwrap();
        add_note(&svc, &t, "Save 4").unwrap();
        assert_eq!(categories_in(&shop.db(), &key, Damage::Refuse).unwrap().len(), 4);

        // Time to write the file afresh: nothing is lost and the old one is kept.
        let size = || std::fs::metadata(shop.db()).unwrap().len();
        let grown = size();
        svc.tail.lock().unwrap().as_mut().unwrap().rewrite_now();
        add_note(&svc, &t, "Save 5").unwrap();
        assert!(size() <= grown);
        assert_eq!(categories_in(&shop.db(), &key, Damage::Refuse).unwrap().len(), 5);
        let same_copy = || std::fs::read(crypto::previous_copy_path(&shop.db())).unwrap() == std::fs::read(shop.db()).unwrap();
        assert!(same_copy());
        add_note(&svc, &t, "Save 6").unwrap();
        assert!(same_copy());

        // The second copy is made again if it is gone, or missed something while the app was closed.
        std::fs::remove_file(crypto::previous_copy_path(&shop.db())).unwrap();
        add_note(&svc, &t, "Save 7").unwrap();
        assert!(!crypto::previous_copy_path(&shop.db()).exists() || same_copy());
        add_note(&svc, &t, "Save 8").unwrap();
        assert!(same_copy());
        drop(svc);
        std::fs::write(crypto::previous_copy_path(&shop.db()), b"cut").unwrap();
        drop(shop.open());
        assert!(same_copy());
    }

    #[test]
    fn files_and_backups_in_the_old_format_still_work() {
        let shop = TempShop::new();
        {
            let svc = shop.open();
            let t = svc.login("admin", "admin123").unwrap().token;
            add_note(&svc, &t, "Save 1").unwrap();
            let su = svc.login("suadmin", "suadmin123").unwrap().token;
            let backup = svc.backup_database(&su, "").unwrap();
            // What an older version writes, and can restore.
            assert_eq!(&std::fs::read(&backup).unwrap()[..8], crypto::ENC_MAGIC);
            drop(svc);
            std::fs::copy(&backup, shop.db()).unwrap();
        }
        let svc = shop.open();
        let t = svc.login("admin", "admin123").unwrap().token;
        assert!(has_note(&svc, &t, "Save 1"));
        add_note(&svc, &t, "Save 2").unwrap();
        let su = svc.login("suadmin", "suadmin123").unwrap().token;
        let first = svc.list_backups(&su).unwrap().last().unwrap().filename.clone();
        svc.restore_database(&su, &first, "suadmin123").unwrap();
        let t = svc.login("admin", "admin123").unwrap().token;
        assert!(has_note(&svc, &t, "Save 1") && !has_note(&svc, &t, "Save 2"));
        add_note(&svc, &t, "Save 3").unwrap();
        drop(svc);
        let svc = shop.open();
        let t = svc.login("admin", "admin123").unwrap().token;
        assert!(has_note(&svc, &t, "Save 3") && !has_note(&svc, &t, "Save 2"));
    }

    #[test]
    fn large_backups_are_checked_too() {
        let shop = TempShop::new();
        let svc = shop.open();
        svc.lock().execute_batch("CREATE TABLE big (b BLOB); INSERT INTO big VALUES (zeroblob(5000000));").unwrap();
        svc.persist(&svc.lock()).unwrap();
        let path = svc.write_encrypted_backup_file(&svc.lock(), &shop.0, "tilvo_backup_big.db.enc").unwrap();
        let key = crypto::load_existing_key(&shop.db()).unwrap();
        assert_eq!(&std::fs::read(&path).unwrap()[..8], datafile::MAGIC);
        assert!(datafile::is_readable(&key, &path));
        assert_eq!(categories_in(&path, &key, Damage::Refuse).unwrap().len(), 0);
    }

    #[test]
    fn leftovers_of_a_power_cut_are_removed() {
        let shop = TempShop::new();
        drop(shop.open());
        let name = |n: &str| shop.0.join(n);
        let left = name(".retail_pos.db.enc.0a1b2c3d.tmp");
        let others = [name(".retail_pos.db.enc.notes.tmp"), name(".else.db.enc.0a1b2c3d.tmp"), name("0a1b2c3d.tmp")];
        std::fs::write(&left, b"x").unwrap();
        for o in &others {
            std::fs::write(o, b"x").unwrap();
        }
        drop(shop.open());
        assert!(!left.exists());
        assert!(others.iter().all(|o| o.exists()));
    }

    #[test]
    fn password_backups_of_any_size_open_on_another_computer() {
        for big in [false, true] {
            let (shop, other) = (TempShop::new(), TempShop::new());
            let svc = shop.open();
            let key = crypto::load_existing_key(&shop.db()).unwrap();
            let header = crypto::new_backup_header(&key, "blue-lotus-42").unwrap();
            let conn = svc.lock();
            PosService::store_backup_header(&conn, &header).unwrap();
            if big {
                conn.execute_batch("CREATE TABLE filler (b BLOB); INSERT INTO filler VALUES (randomblob(6000000));").unwrap();
            }
            let path = svc.write_encrypted_backup_file(&conn, &shop.0, "tilvo_backup_x.db.enc").unwrap();
            let blob = std::fs::read(&path).unwrap();
            assert!(blob.starts_with(crypto::BK_MAGIC));
            let inner = &blob[crypto::BACKUP_HEADER_LEN..][..8];
            assert_eq!(inner, if big { datafile::MAGIC } else { crypto::ENC_MAGIC });
            assert!(datafile::is_readable(&key, &path));

            drop(other.open());
            let other_key = crypto::load_existing_key(&other.db()).unwrap();
            assert!(!datafile::is_readable(&other_key, &path));
            let open = |b: &[u8], pw| datafile::open_backup(&other_key, b, b.len() as u64, pw);
            assert!(open(&blob, None).is_err());
            assert!(open(&blob, Some("wrong-one")).is_err());
            let (store, new_header) = open(&blob, Some("blue-lotus-42")).unwrap();
            let copy = ramdb::connect(store).unwrap();
            let count = |c: &Connection| c.query_row("SELECT COUNT(*) FROM products", [], |r| r.get::<_, i64>(0)).unwrap();
            assert_eq!(count(&copy), count(&conn));
            assert_eq!(crypto::backup_key(&other_key, &new_header.unwrap()).unwrap(), crypto::backup_key(&key, &header).unwrap());
            for at in [60, crypto::BACKUP_HEADER_LEN + 60, blob.len() / 2, blob.len() - 1] {
                let mut bad = blob.clone();
                bad[at] ^= 1;
                assert!(open(&bad, Some("blue-lotus-42")).is_err(), "byte {}", at);
                assert!(open(&blob[..at], Some("blue-lotus-42")).is_err(), "cut at {}", at);
            }
        }
    }

    #[test]
    fn sales_report_matches_plain_sql() {
        let svc = PosService::open_in_memory_demo().unwrap();
        let t = svc.login("admin", "admin123").unwrap().token;
        svc.lock()
            .execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 900)
                 INSERT INTO sales (invoice_no, subtotal_paise, taxable_paise, total_tax_paise, grand_total_paise, payment_method, cash_paise, status, created_at)
                 SELECT 'T' || i, i, i * 7, i * 3, i * 10, 'cash', i, CASE WHEN i % 11 = 0 THEN 'voided' ELSE 'completed' END,
                        datetime('2026-01-01', '+' || (CASE WHEN i % 50 = 0 THEN i % 40 ELSE i / 3 END) || ' days', '+' || (i % 24) || ' hours') FROM n;
                 INSERT INTO sale_items (sale_id, sku, name, hsn_code, qty, unit_price_paise, gst_rate_bps, taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise)
                 SELECT s.id, 'S' || ((s.id * k.i) % 37), 'Name ' || (s.id % 5), CASE s.id % 4 WHEN 0 THEN '  ' WHEN 1 THEN ' 10' ELSE '10' || k.i END,
                        0.125 * k.i, 100, (s.id % 3) * 500, s.id * k.i, k.i, k.i + 1, s.id % 2, s.id * 13 % 1009
                 FROM sales s, (SELECT 1 AS i UNION SELECT 2 UNION SELECT 3) k WHERE s.invoice_no LIKE 'T%';
                 UPDATE sales SET status = 'refunded', refunded_at = datetime(created_at, '+45 days') WHERE invoice_no LIKE 'T%' AND status = 'completed' AND id % 13 = 0;
                 UPDATE sales SET status = 'refunded' WHERE invoice_no LIKE 'T%' AND status = 'completed' AND id % 97 = 0;
                 INSERT INTO sale_returns (return_no, sale_id, invoice_no, refund_tax_reversal_paise, cash_refund_paise, refunded_by, refunded_at)
                 SELECT 'CN' || id, id, invoice_no, 5, 0, 'admin', datetime(created_at, '+33 days') FROM sales WHERE invoice_no LIKE 'T%' AND status <> 'voided' AND id % 7 = 0;
                 INSERT INTO sale_return_items (return_id, sale_item_id, sku, name, qty, taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise)
                 SELECT r.id, si.id, si.sku, si.name, si.qty / 2, si.taxable_paise / 2, 1, 1, 0, si.total_paise / 2
                 FROM sale_returns r JOIN sale_items si ON si.sale_id = r.sale_id WHERE r.return_no LIKE 'CN%' AND si.id % 3 > 0;",
            )
            .unwrap();
        for (from, to) in [("2026-01-01", "2026-12-31"), ("2026-01-05", "2026-01-05"), ("2026-02-01", "2026-02-28"), ("2026-06-01", "2026-06-30"), ("2020-01-01", "2020-01-02")] {
            let rep = svc.get_sales_report(&t, Some(from), Some(to)).unwrap();
            let conn = svc.lock();
            let list = |sql: &str| -> Vec<String> {
                let sql = sql.replace("PERIOD", &format!("{} si WHERE DATE(si.at) BETWEEN ?1 AND ?2", PosService::SOLD_AND_RETURNED));
                let mut stmt = conn.prepare(&sql).unwrap();
                let rows = stmt.query_map([from, to], |r| r.get(0)).unwrap();
                rows.map(|r| r.unwrap()).collect()
            };
            assert_eq!(
                rep.gst_slabs.iter().map(|g| format!("{}|{}|{}|{}|{}|{}", g.gst_rate_bps, g.taxable_paise, g.cgst_paise, g.sgst_paise, g.igst_paise, g.total_tax_paise)).collect::<Vec<_>>(),
                list("SELECT gst_rate_bps || '|' || SUM(sign * si.taxable_paise) || '|' || SUM(sign * si.cgst_paise) || '|' || SUM(sign * si.sgst_paise) || '|' || SUM(sign * si.igst_paise) || '|' || SUM(sign * (si.cgst_paise + si.sgst_paise + si.igst_paise)) FROM PERIOD GROUP BY gst_rate_bps ORDER BY gst_rate_bps")
            );
            assert_eq!(
                rep.hsn_summary.iter().map(|h| format!("{}|{}|{:.3}|{}|{}", h.hsn_code, h.gst_rate_bps, h.total_qty, h.taxable_paise, h.total_tax_paise)).collect::<Vec<_>>(),
                list("SELECT h || '|' || g || '|' || printf('%.3f', q) || '|' || t || '|' || x FROM (SELECT CASE WHEN TRIM(si.hsn_code) = '' THEN 'N/A' ELSE TRIM(si.hsn_code) END h, si.gst_rate_bps g, SUM(sign * si.qty) q, SUM(sign * si.taxable_paise) t, SUM(sign * (si.cgst_paise + si.sgst_paise + si.igst_paise)) x FROM PERIOD GROUP BY h, g ORDER BY h, g)")
            );
            assert_eq!(
                rep.top_products.iter().map(|p| format!("{}|{}|{:.3}|{}", p.sku, p.name, p.qty_sold, p.revenue_paise)).collect::<Vec<_>>(),
                list("SELECT si.sku || '|' || MAX(si.name) || '|' || printf('%.3f', SUM(sign * si.qty)) || '|' || SUM(sign * si.total_paise) FROM PERIOD GROUP BY si.sku HAVING SUM(sign * si.qty) > 0.0005 ORDER BY SUM(sign * si.total_paise) DESC, si.sku LIMIT 10")
            );
            let day = "SELECT d || '|' || SUM(n) || '|' || SUM(g) || '|' || SUM(t) FROM (
                         SELECT DATE(created_at) d, 1 n, grand_total_paise g, 0 t FROM sales WHERE status IN ('completed', 'refunded') AND DATE(created_at) BETWEEN ?1 AND ?2
                         UNION ALL SELECT DATE(at), 0, 0, sign * (cgst_paise + sgst_paise + igst_paise) FROM PERIOD) GROUP BY d ORDER BY d";
            assert_eq!(
                rep.daily_breakdown.iter().map(|d| format!("{}|{}|{}|{}", d.date, d.bill_count, d.gross_sales_paise, d.tax_paise)).collect::<Vec<_>>(),
                list(day)
            );
            let sums = "SELECT COUNT(*) || '|' || COALESCE(SUM(grand_total_paise), 0) FROM sales WHERE status IN ('completed', 'refunded') AND DATE(created_at) BETWEEN ?1 AND ?2";
            assert_eq!(vec![format!("{}|{}", rep.bill_count, rep.gross_sales_paise)], list(sums));
            let cash = "SELECT '' || COALESCE(SUM(cash_paise), 0) FROM sales WHERE status = 'completed' AND DATE(created_at) BETWEEN ?1 AND ?2";
            assert_eq!(vec![rep.cash_paise.to_string()], list(cash));
            let tax = "SELECT COALESCE(SUM(sign * taxable_paise), 0) || '|' || COALESCE(SUM(sign * (cgst_paise + sgst_paise + igst_paise)), 0) FROM PERIOD";
            assert_eq!(vec![format!("{}|{}", rep.taxable_paise, rep.total_tax_paise)], list(tax));
        }
    }

    #[test]
    fn unreadable_daily_backup_is_written_again() {
        let shop = TempShop::new();
        let svc = shop.open();
        let dir = shop.0.join("backups");
        std::fs::create_dir_all(&dir).unwrap();
        let today = dir.join(format!("tilvo_backup_daily_{}.db.enc", PosService::today_str()));
        std::fs::write(&today, b"cut off").unwrap();
        assert!(svc.run_scheduled_backup_if_due().unwrap().is_some());
        let key = crypto::load_existing_key(&shop.db()).unwrap();
        assert!(crypto::decrypt_bytes(&key, &std::fs::read(&today).unwrap()).is_ok());
    }

    #[test]
    fn wrong_clock_cannot_delete_every_daily_backup() {
        let shop = TempShop::new();
        for day in 1..=20 {
            std::fs::write(shop.0.join(format!("tilvo_backup_daily_2001-01-{:02}.db.enc", day)), b"x").unwrap();
        }
        PosService::prune_daily_backups(&shop.0, 30);
        let mut left: Vec<String> = std::fs::read_dir(&shop.0)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(left.len(), MIN_DAILY_BACKUPS);
        assert_eq!(left.last().unwrap(), "tilvo_backup_daily_2001-01-20.db.enc");
    }

    #[test]
    fn impossible_amounts_are_refused() {
        let svc = PosService::open_in_memory_demo().unwrap();
        let admin = svc.login("admin", "admin123").unwrap();
        for paise in [MAX_AMOUNT_PAISE + 1, i64::MAX] {
            let r = svc.open_shift(&admin.token, OpenShiftRequest { opening_float_paise: paise, notes: String::new() });
            assert!(matches!(r, Err(PosError::Validation(_))));
            assert!(PosService::resolve_payment_amounts("cash", 100, 0, 0, 0, paise).is_err());
        }
        assert!(PosService::resolve_payment_amounts("cash", 100, 0, 0, 0, 500).is_ok());
    }

    #[test]
    fn encrypted_db_persistence_tamper_and_backup() {
        let dir = std::env::temp_dir().join(format!("tilvosmartbills_enc_test_{}", crate::security::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let db_file = dir.join("retail_pos.db.enc");

        // Create encrypted DB & persist a sale
        let inv_no = {
            let svc = PosService::open_with_mode(&db_file, true).unwrap();
            let admin = svc.login("admin", "admin123").unwrap();
            let prod = svc.list_products(&admin.token, None, None, false, false).unwrap()[0].clone();
            let sale = svc
                .checkout(
                    &admin.token,
                    CheckoutRequest {
                        items: vec![CartLineInput {
                            product_id: prod.id,
                            qty: 1.0,
                            unit_price_paise: None,
                            line_discount_paise: 0,
                        }],
                        customer_id: None,
                        supply_type: SupplyType::Intra,
                        discount_type: DiscountType::None,
                        discount_value: 0.0,
                        tax_inclusive: Some(true),
                        no_gst: false,
                    round_off: None,
                        payment_method: "cash".into(),
                        cash_paise: 0,
                        upi_paise: 0,
                        card_paise: 0,
                        tendered_paise: 500_000,
                        notes: "Encrypted sale".into(),
                        held_bill_id: None,
                    invoice_date: None,
                    client_request_id: None,
                    },
                )
                .unwrap();

            // Verify on-disk file is encrypted (starts with BPOSENC2, NOT SQLite format 3)
            let raw = std::fs::read(&db_file).unwrap();
            assert_eq!(&raw[..8], datafile::MAGIC);
            assert!(!raw.windows(15).any(|w| w == b"SQLite format 3"));

            // Admin cannot manage backups or users; only su-admin can
            assert!(svc.backup_database(&admin.token, "").is_err());
            assert!(svc.list_users(&admin.token).is_err());
            assert!(svc.list_backups(&admin.token).is_err());

            let su = svc.login("suadmin", "suadmin123").unwrap();
            let bk_path = svc.backup_database(&su.token, "").unwrap();
            assert!(bk_path.ends_with(".db.enc"));
            let bk_raw = std::fs::read(&bk_path).unwrap();
            assert_eq!(&bk_raw[..8], crypto::ENC_MAGIC);
            let list = svc.list_backups(&su.token).unwrap();
            assert!(!list.is_empty());
            sale.invoice_no
        };

        // Reopen encrypted DB and verify data survived
        {
            let svc = PosService::open_with_mode(&db_file, true).unwrap();
            let admin = svc.login("admin", "admin123").unwrap();
            let sales = svc.list_sales(&admin.token, None, None, None, 20).unwrap();
            assert_eq!(sales.len(), 1);
            assert_eq!(sales[0].invoice_no, inv_no);
        }

        // Flip 1 byte -> must fail decryption
        let mut tampered = std::fs::read(&db_file).unwrap();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        std::fs::write(&db_file, tampered).unwrap();
        assert!(PosService::open(&db_file).is_err());

        // Clean up temp test directory
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn categories_auto_insert_rename_and_delete_guard() {
        let svc = PosService::open_in_memory_demo().unwrap();
        let cashier = svc.login("cashier", "cashier123").unwrap();
        let admin = svc.login("admin", "admin123").unwrap();

        // Cashier blocked from category management
        assert!(svc.list_category_records(&cashier.token).is_err());
        assert!(svc
            .upsert_category(
                &cashier.token,
                UpsertCategoryRequest {
                    id: None,
                    name: "Blocked".into(),
                },
            )
            .is_err());

        // Adding a product with a brand-new category auto-inserts it into categories table
        let prod = svc
            .upsert_product(
                &admin.token,
                UpsertProductRequest {
                    id: None,
                    sku: "CAT-001".into(),
                    barcode: String::new(),
                    name: "Organic Honey".into(),
                    category: "Wellness".into(),
                    hsn_code: "0409".into(),
                    unit: "jar".into(),
                    price_paise: 32000,
                    cost_paise: 24000,
                    gst_rate_bps: 500,
                    stock_qty: 10.0,
                    low_stock_threshold: 2.0,
                    active: true,
                },
            )
            .unwrap();
        let cats = svc.list_category_records(&admin.token).unwrap();
        let wellness = cats.iter().find(|c| c.name == "Wellness").unwrap().clone();
        assert_eq!(wellness.product_count, 1);

        // Delete blocked while product uses it
        assert!(svc.delete_category(&admin.token, wellness.id).is_err());

        // Rename propagates to product
        let renamed = svc
            .upsert_category(
                &admin.token,
                UpsertCategoryRequest {
                    id: Some(wellness.id),
                    name: "Health & Wellness".into(),
                },
            )
            .unwrap();
        assert_eq!(renamed.name, "Health & Wellness");
        assert_eq!(renamed.product_count, 1);
        let fetched = svc
            .list_products(&admin.token, Some(&prod.sku), None, false, false)
            .unwrap();
        assert_eq!(fetched[0].category, "Health & Wellness");

        // Unused category can be created and deleted
        let temp_cat = svc
            .upsert_category(
                &admin.token,
                UpsertCategoryRequest {
                    id: None,
                    name: "Temp Unused".into(),
                },
            )
            .unwrap();
        assert_eq!(temp_cat.product_count, 0);
        assert!(svc.delete_category(&cashier.token, temp_cat.id).is_err());
        svc.delete_category(&admin.token, temp_cat.id).unwrap();
    }

    #[test]
    fn refund_password_toggle_repurchase_and_expenses_tracker() {
        let svc = PosService::open_in_memory_demo().unwrap();
        let cashier = svc.login("cashier", "cashier123").unwrap();
        let admin = svc.login("admin", "admin123").unwrap();
        let prod = svc.list_products(&admin.token, None, None, false, false).unwrap()[0].clone();
        let start_stock = prod.stock_qty;

        // Place a bill and refund with default require_refund_password=true
        let sale = svc
            .checkout(
                &admin.token,
                CheckoutRequest {
                    items: vec![CartLineInput {
                        product_id: prod.id,
                        qty: 2.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    }],
                    customer_id: Some(1),
                    supply_type: SupplyType::Intra,
                    discount_type: DiscountType::Percent,
                    discount_value: 10.0,
                    tax_inclusive: Some(true),
                    no_gst: false,
                    round_off: None,
                    payment_method: "upi".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 0,
                    notes: "Original sale".into(),
                    held_bill_id: None,
                    invoice_date: None,
                    client_request_id: None,
                },
            )
            .unwrap();

        assert!(svc.refund_sale(&admin.token, sale.id, "No pw", None).is_err());
        let refunded = svc
            .refund_sale(&admin.token, sale.id, "Customer return", Some("admin123"))
            .unwrap();
        assert_eq!(refunded.status, "refunded");

        // Cashier cannot repurchase
        assert!(svc
            .repurchase_sale(
                &cashier.token,
                RepurchaseSaleRequest {
                    id: sale.id,
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: sale.grand_total_paise,
                    notes: String::new(),
                },
            )
            .is_err());

        // Admin repurchases refunded invoice -> new sequential invoice, stock deducted, old stays refunded
        let rep = svc
            .repurchase_sale(
                &admin.token,
                RepurchaseSaleRequest {
                    id: sale.id,
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: sale.grand_total_paise + 5000,
                    notes: "Customer changed mind".into(),
                },
            )
            .unwrap();
        assert_ne!(rep.id, sale.id);
        assert_ne!(rep.invoice_no, sale.invoice_no);
        assert_eq!(rep.status, "completed");
        assert_eq!(rep.grand_total_paise, sale.grand_total_paise);
        assert!(rep.notes.contains(&sale.invoice_no));
        assert_eq!(svc.get_sale(&admin.token, sale.id).unwrap().status, "refunded");

        let after_rep = svc.list_products(&admin.token, Some(&prod.sku), None, false, false).unwrap();
        assert!((after_rep[0].stock_qty - (start_stock - 2.0)).abs() < 1e-6);

        // Toggle require_refund_password = false and show_bill_preview = false
        let mut settings = svc.get_settings(&admin.token).unwrap();
        settings.require_refund_password = false;
        settings.show_bill_preview = false;
        assert!(svc.update_settings(&admin.token, settings.clone()).is_err());
        let saved = svc
            .update_settings_confirmed(&admin.token, settings, Some("admin123"))
            .unwrap();
        assert!(!saved.require_refund_password);
        assert!(!saved.show_bill_preview);

        // Refund repurchased bill WITHOUT password succeeds when toggle is off
        let rep_refunded = svc.refund_sale(&admin.token, rep.id, "No pw needed", None).unwrap();
        assert_eq!(rep_refunded.status, "refunded");

        // Shop Expenses Tracker (admin-only CRUD + CSV + SalesReport integration)
        assert!(svc.list_expenses(&cashier.token, None, None, None, None, 50).is_err());
        let exp = svc
            .upsert_expense(
                &admin.token,
                UpsertExpenseRequest {
                    id: None,
                    expense_date: String::new(),
                    category: "Rent".into(),
                    description: "Shop Monthly Electricity".into(),
                    amount_paise: 150000,
                    initial_paid_paise: None,
                    due_date: String::new(),
                    payment_method: "upi".into(),
                    vendor: "BESCOM".into(),
                    notes: "Counter meter".into(),
                },
            )
            .unwrap();
        assert_eq!(exp.amount_paise, 150000);
        let csv_out = svc.export_expenses_csv(&admin.token, None, None).unwrap();
        assert!(csv_out.contains("Shop Monthly Electricity"));

        // Make one live sale so report net cash flow is non-zero
        let live_sale = svc
            .checkout(
                &admin.token,
                CheckoutRequest {
                    items: vec![CartLineInput {
                        product_id: prod.id,
                        qty: 1.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    }],
                    customer_id: None,
                    supply_type: SupplyType::Intra,
                    discount_type: DiscountType::None,
                    discount_value: 0.0,
                    tax_inclusive: Some(true),
                    no_gst: false,
                    round_off: None,
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 500_000,
                    notes: String::new(),
                    held_bill_id: None,
                    invoice_date: None,
                    client_request_id: None,
                },
            )
            .unwrap();

        let admin_report = svc.get_sales_report(&admin.token, None, None).unwrap();
        assert_eq!(admin_report.total_expenses_paise, 150000);
        assert_eq!(
            admin_report.net_cash_flow_paise,
            live_sale.grand_total_paise - 150000
        );

        assert!(svc.get_sales_report(&cashier.token, None, None).is_err());

        assert!(svc.delete_expense(&cashier.token, exp.id).is_err());
        assert!(svc.delete_expense(&admin.token, exp.id).is_err());
        let ep_id = svc.list_expense_payments(&admin.token, exp.id).unwrap()[0].id;
        svc.void_expense_payment(
            &admin.token,
            VoidPaymentRequest {
                payment_id: ep_id,
                reason: "Test cleanup".into(),
            },
        )
        .unwrap();
        svc.delete_expense(&admin.token, exp.id).unwrap();
        assert!(svc.list_expenses(&admin.token, None, None, None, None, 50).unwrap().is_empty());
    }

    #[test]
    fn invoice_sequence_rolls_past_9999() {
        let svc = PosService::open_in_memory_demo().unwrap();
        let conn = svc.lock();
        let year = Local::now().format("%Y").to_string();
        let inv9999 = format!("INV-{}-9999", year);
        conn.execute(
            "INSERT INTO sales (
                invoice_no, subtotal_paise, taxable_paise, grand_total_paise, payment_method, status, created_at
             ) VALUES (?1, 100, 100, 100, 'cash', 'completed', '2026-01-01 00:00:00')",
            params![inv9999],
        )
        .unwrap();
        let next1 = PosService::next_invoice_no(&conn, "INV").unwrap();
        assert_eq!(next1, format!("INV-{}-10000", year));
        conn.execute(
            "INSERT INTO sales (
                invoice_no, subtotal_paise, taxable_paise, grand_total_paise, payment_method, status, created_at
             ) VALUES (?1, 100, 100, 100, 'cash', 'completed', '2026-01-01 00:00:01')",
            params![next1],
        )
        .unwrap();
        let next2 = PosService::next_invoice_no(&conn, "INV").unwrap();
        assert_eq!(next2, format!("INV-{}-10001", year));
    }
}
