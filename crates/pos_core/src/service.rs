use crate::crypto;
use crate::db::{init_schema_and_seed, init_schema_and_seed_with_mode};
use crate::error::{PosError, PosResult};
use crate::gst::{compute_quote, PricingLine};
use crate::models::*;
use crate::security::{hash_password, random_hex, verify_password};
use chrono::Local;
use rusqlite::{params, Connection, DatabaseName, OptionalExtension};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::Mutex;

pub struct PosService {
    conn: Mutex<Connection>,
    db_path: String,
    enc_key: Option<[u8; crypto::KEY_LEN]>,
    demo_mode: bool,
}

impl PosService {
    fn normalize_encrypted_path(path: &Path) -> (PathBuf, Option<PathBuf>) {
        let s = path.to_string_lossy();
        if s.ends_with(".enc") {
            let legacy = s.strip_suffix(".enc").map(PathBuf::from);
            (path.to_path_buf(), legacy)
        } else {
            (PathBuf::from(format!("{}.enc", s)), Some(path.to_path_buf()))
        }
    }

    fn load_bytes_into_memory_conn(bytes: &[u8]) -> PosResult<Connection> {
        let mut conn = Connection::open_in_memory()?;
        if !bytes.is_empty() {
            let ptr = unsafe { rusqlite::ffi::sqlite3_malloc64(bytes.len() as u64) } as *mut u8;
            let Some(non_null) = NonNull::new(ptr) else {
                return Err(PosError::Validation("Out of memory loading SQLite database".into()));
            };
            unsafe {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                let owned = rusqlite::serialize::OwnedData::from_raw_nonnull(non_null, bytes.len());
                conn.deserialize(DatabaseName::Main, owned, false)?;
            }
        }
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        Ok(conn)
    }

    /// Open (or create) the AES-256-GCM encrypted SQLite database.
    /// Uses clean retail mode by default; seeds demo data only when compiled with `--features demo`.
    pub fn open<P: AsRef<Path>>(path: P) -> PosResult<Self> {
        Self::open_with_mode(path, cfg!(feature = "demo"))
    }

    /// Open (or create) the AES-256-GCM encrypted SQLite database with explicit mode selection.
    /// The database is decrypted strictly in RAM - zero plaintext SQLite files touch disk.
    /// If a legacy unencrypted `.db` exists, it is migrated to `.db.enc` and shredded.
    pub fn open_with_mode<P: AsRef<Path>>(path: P, seed_demo: bool) -> PosResult<Self> {
        let (enc_path, legacy_path_opt) = Self::normalize_encrypted_path(path.as_ref());
        if let Some(parent) = enc_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let key = crypto::load_or_create_key(&enc_path)?;

        let mut migrated_legacy = None;
        let conn = if enc_path.is_file() {
            let blob = std::fs::read(&enc_path)?;
            let plain = crypto::decrypt_bytes(&key, &blob)?;
            let conn = Self::load_bytes_into_memory_conn(&plain)?;
            init_schema_and_seed_with_mode(&conn, seed_demo)?;
            conn
        } else if let Some(ref legacy_path) = legacy_path_opt {
            if legacy_path.is_file() {
                let plain = std::fs::read(legacy_path)?;
                let conn = Self::load_bytes_into_memory_conn(&plain)?;
                init_schema_and_seed_with_mode(&conn, seed_demo)?;
                migrated_legacy = Some(legacy_path.clone());
                conn
            } else {
                let conn = Connection::open_in_memory()?;
                init_schema_and_seed_with_mode(&conn, seed_demo)?;
                conn
            }
        } else {
            let conn = Connection::open_in_memory()?;
            init_schema_and_seed_with_mode(&conn, seed_demo)?;
            conn
        };

        let svc = Self {
            conn: Mutex::new(conn),
            db_path: enc_path.to_string_lossy().to_string(),
            enc_key: Some(key),
            demo_mode: seed_demo,
        };
        {
            let guard = svc.lock();
            svc.persist(&guard)?;
        }
        if let Some(legacy_path) = migrated_legacy {
            let check_blob = std::fs::read(&enc_path)?;
            let _ = crypto::decrypt_bytes(&key, &check_blob)?;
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
        })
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

    fn validate_gstin(raw: &str) -> PosResult<String> {
        let g = raw.trim().to_uppercase();
        if !g.is_empty() && (g.len() != 15 || !g.chars().all(|c| c.is_ascii_alphanumeric())) {
            return Err(PosError::Validation(
                "GSTIN must be exactly 15 alphanumeric characters (or leave blank)".into(),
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
        let conn = self.lock();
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
        let store_name = req.store_name.trim().to_string();
        if store_name.is_empty() {
            return Err(PosError::Validation("Store name is required".into()));
        }
        let gstin = Self::validate_gstin(&req.gstin)?;
        let state_code = Self::validate_state_code(&req.state_code)?;
        let username = req.admin_username.trim().to_string();
        let display_name = req.admin_display_name.trim().to_string();
        if username.len() < 3 {
            return Err(PosError::Validation(
                "Admin username must be at least 3 characters".into(),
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
        if display_name.is_empty() {
            return Err(PosError::Validation(
                "Admin display name is required".into(),
            ));
        }
        if req.admin_password.len() < 6 {
            return Err(PosError::Validation(
                "Admin password must be at least 6 characters".into(),
            ));
        }
        let prefix = if req.invoice_prefix.trim().is_empty() {
            "INV".to_string()
        } else {
            req.invoice_prefix.trim().to_uppercase()
        };

        let mut settings = StoreSettings::default_clean_retail();
        settings.store_name = store_name;
        settings.store_phone = req.store_phone.trim().to_string();
        settings.store_address = req.store_address.trim().to_string();
        settings.gstin = gstin;
        settings.state_code = state_code;
        settings.state_name = req.state_name.trim().to_string();
        settings.invoice_prefix = prefix;

        let now = Self::now_str();
        let token = random_hex(24);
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
            params![username, display_name, hash_password(&req.admin_password), now],
        )?;
        let user_id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO sessions (token, user_id, created_at) VALUES (?1, ?2, ?3)",
            params![token, user_id, now],
        )?;
        tx.commit()?;
        self.persist(&conn)?;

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

    /// Serialize the in-memory SQLite database and atomically persist it encrypted with AES-256-GCM.
    fn persist(&self, conn: &Connection) -> PosResult<()> {
        let Some(ref key) = self.enc_key else {
            return Ok(());
        };
        let data = conn.serialize(DatabaseName::Main)?;
        let encrypted = crypto::encrypt_bytes(key, &data)?;
        crypto::atomic_write(Path::new(&self.db_path), &encrypted)?;
        Ok(())
    }

    pub fn db_path(&self) -> &str {
        &self.db_path
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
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
        if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(&created_at, "%Y-%m-%d %H:%M:%S") {
            let age_secs = (Local::now().naive_local() - dt).num_seconds();
            if age_secs > 30 * 24 * 3600 {
                let _ = conn.execute("DELETE FROM sessions WHERE token = ?1", params![trimmed]);
                return Err(PosError::Unauthorized);
            }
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
        let now = Self::now_str();
        let details_trim: String = details.chars().take(600).collect();
        let _ = conn.execute(
            "INSERT INTO activity_logs (user_id, username, role, action, entity_type, entity_id, details, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![user_id, username, role, action, entity_type, entity_id, details_trim, now],
        );
    }

    // -------------------------------------------------------------------------
    // Authentication & Users
    // -------------------------------------------------------------------------

    pub fn login(&self, username: &str, password: &str) -> PosResult<LoginResponse> {
        let conn = self.lock();
        let row: Option<(i64, String, String, String, String, i64, String, String)> = conn
            .query_row(
                "SELECT id, username, display_name, password_hash, role, active, COALESCE(font_size, 'normal'), created_at
                 FROM users WHERE username = ?1",
                params![username.trim()],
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
            .optional()?;

        let Some((id, uname, display_name, pw_hash, role, active, font_size, created_at)) = row
        else {
            crate::security::verify_dummy(password);
            return Err(PosError::Validation(
                "Invalid username or password".to_string(),
            ));
        };
        let pw_ok = verify_password(password, &pw_hash);
        if !pw_ok || active == 0 {
            return Err(PosError::Validation(
                "Invalid username or password".to_string(),
            ));
        }

        if crate::security::needs_rehash(&pw_hash) {
            let _ = conn.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                params![hash_password(password), id],
            );
        }

        let token = random_hex(24);
        let now = Self::now_str();
        conn.execute(
            "INSERT INTO sessions (token, user_id, created_at) VALUES (?1, ?2, ?3)",
            params![token, id, now],
        )?;
        let role_enum = UserRole::from_db(&role);
        Self::log_activity(
            &conn,
            Some(id),
            &uname,
            role_enum.as_str(),
            "LOGIN",
            "user",
            &id.to_string(),
            &format!("Signed in as {} ({})", uname, role_enum.as_str()),
        );
        self.persist(&conn)?;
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
        let conn = self.lock();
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
        self.persist(&conn)?;
        Ok(())
    }

    pub fn get_session(&self, token: &str) -> PosResult<(User, StoreSettings)> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        Ok((user, settings))
    }

    pub fn set_my_font_size(&self, token: &str, font_size: &str) -> PosResult<User> {
        let conn = self.lock();
        let mut user = Self::require_user(&conn, token)?;
        let normalized = normalize_font_size(font_size);
        conn.execute(
            "UPDATE users SET font_size = ?1 WHERE id = ?2",
            params![normalized, user.id],
        )?;
        self.persist(&conn)?;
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
        let conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        let username = req.username.trim().to_string();
        let display_name = req.display_name.trim().to_string();
        if username.len() < 3 {
            return Err(PosError::Validation(
                "Username must be at least 3 characters".into(),
            ));
        }
        if req.password.len() < 6 {
            return Err(PosError::Validation(
                "Password must be at least 6 characters".into(),
            ));
        }
        if display_name.is_empty() {
            return Err(PosError::Validation("Display name is required".into()));
        }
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
        conn.execute(
            "INSERT INTO users (username, display_name, password_hash, role, active, font_size, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, ?6)",
            params![
                username,
                display_name,
                hash_password(&req.password),
                req.role.as_str(),
                font_size,
                now
            ],
        )?;
        let id = conn.last_insert_rowid();
        Self::log_activity(
            &conn,
            Some(su.id),
            &su.username,
            su.role.as_str(),
            "USER_CREATE",
            "user",
            &id.to_string(),
            &format!("Created user '{}' ({})", username, req.role.as_str()),
        );
        self.persist(&conn)?;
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
        let conn = self.lock();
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
        let display_name = req.display_name.trim().to_string();
        if display_name.is_empty() {
            return Err(PosError::Validation("Display name is required".into()));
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
        if let Some(new_pw) = validated_new_pw {
            tx.execute(
                "UPDATE users SET password_hash = ?1 WHERE id = ?2",
                params![hash_password(&new_pw), req.id],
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
        tx.commit()?;
        let updated = conn.query_row(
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
            &conn,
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
        self.persist(&conn)?;
        Ok(updated)
    }

    pub fn delete_user(&self, token: &str, user_id: i64) -> PosResult<()> {
        let conn = self.lock();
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
        self.persist(&conn)?;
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
        let conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        if settings.store_name.trim().is_empty() {
            return Err(PosError::Validation("Store name is required".into()));
        }
        settings.gstin = Self::validate_gstin(&settings.gstin)?;
        settings.state_code = Self::validate_state_code(&settings.state_code)?;
        Self::validate_gstin_state_match(&settings.gstin, &settings.state_code)?;
        settings.store_name = settings.store_name.trim().to_string();
        settings.invoice_prefix = Self::validate_invoice_prefix(&settings.invoice_prefix)?;

        let current = Self::load_settings(&conn)?;
        if current.require_refund_password && !settings.require_refund_password {
            if let Some(pw) = confirm_password {
                if pw.is_empty() {
                    return Err(PosError::Validation(
                        "Enter your password to disable refund password protection".into(),
                    ));
                }
                let stored_hash: String = conn.query_row(
                    "SELECT password_hash FROM users WHERE id = ?1",
                    params![admin.id],
                    |r| r.get(0),
                )?;
                if !verify_password(pw, &stored_hash) {
                    return Err(PosError::Forbidden("Incorrect password".into()));
                }
            }
        }

        let mut stmt = conn.prepare("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")?;
        for (k, v) in settings.to_map() {
            stmt.execute(params![k, v])?;
        }
        drop(stmt);
        self.persist(&conn)?;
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
        let auto_check = match auto_raw.trim() {
            "false" | "0" => false,
            _ => true,
        };
        let token = get_key("update_github_token").trim().to_string();
        let issue_token = get_key("issue_github_token").trim().to_string();
        let skipped_version = get_key("update_skipped_version").trim().to_string();
        let last_checked = get_key("update_last_checked").trim().to_string();
        let cfg = UpdateConfig {
            repo,
            auto_check,
            has_token: !token.is_empty(),
            has_issue_token: !issue_token.is_empty(),
            skipped_version,
            last_checked,
        };
        (cfg, token)
    }

    pub fn load_issue_token_internal(&self) -> (String, String) {
        let conn = self.lock();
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
        let issue_tok = get_key("issue_github_token").trim().to_string();
        let upd_tok = get_key("update_github_token").trim().to_string();
        let token = if !issue_tok.is_empty() {
            issue_tok
        } else {
            upd_tok
        };
        (repo, token)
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
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let repo = Self::validate_update_repo(&req.repo)?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_repo', ?)",
            [&repo],
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_auto_check', ?)",
            [if req.auto_check { "true" } else { "false" }],
        )?;
        if req.clear_token {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_github_token', '')",
                [],
            )?;
        } else if let Some(new_tok) = req.github_token {
            let trimmed = new_tok.trim();
            if !trimmed.is_empty() {
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_github_token', ?)",
                    [trimmed],
                )?;
            }
        }
        if req.clear_issue_token {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('issue_github_token', '')",
                [],
            )?;
        } else if let Some(new_tok) = req.issue_github_token {
            let trimmed = new_tok.trim();
            if !trimmed.is_empty() {
                conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('issue_github_token', ?)",
                    [trimmed],
                )?;
            }
        }
        if let Some(skip) = req.skipped_version {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_skipped_version', ?)",
                [skip.trim()],
            )?;
        }
        self.persist(&conn)?;
        Ok(Self::read_update_config(&conn).0)
    }

    pub fn set_update_skipped_version(&self, token: &str, version: &str) -> PosResult<UpdateConfig> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_skipped_version', ?)",
            [version.trim()],
        )?;
        self.persist(&conn)?;
        Ok(Self::read_update_config(&conn).0)
    }

    pub fn record_update_checked(&self, iso_ts: &str) {
        let conn = self.lock();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('update_last_checked', ?)",
            [iso_ts],
        );
        let _ = self.persist(&conn);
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
                    " AND (name LIKE ? ESCAPE '\\' OR sku LIKE ? ESCAPE '\\' OR barcode LIKE ? ESCAPE '\\' OR hsn_code LIKE ? ESCAPE '\\' OR category LIKE ? ESCAPE '\\')",
                );
                let pat = format!("%{}%", Self::escape_like(qt));
                for _ in 0..5 {
                    args.push(pat.clone());
                }
            }
        }
        sql.push_str(" ORDER BY name ASC");

        let mut stmt = conn.prepare(&sql)?;
        let mut products = stmt
            .query_map(rusqlite::params_from_iter(args.iter()), Self::row_to_product)?
            .collect::<Result<Vec<_>, _>>()?;
        if !is_admin {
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
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(PosError::Validation("Category name is required".into()));
        }
        let now = Self::now_str();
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
        tx.commit()?;
        self.persist(&conn)?;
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
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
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
        conn.execute("DELETE FROM categories WHERE id = ?1", params![category_id])?;
        self.persist(&conn)?;
        Ok(())
    }

    pub fn upsert_product(&self, token: &str, req: UpsertProductRequest) -> PosResult<Product> {
        let conn = self.lock();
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
        if req.cost_paise < 0 {
            return Err(PosError::Validation("Cost price cannot be negative".into()));
        }
        if !req.stock_qty.is_finite() || !req.low_stock_threshold.is_finite() {
            return Err(PosError::Validation(
                "Stock quantity and threshold must be valid numbers".into(),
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

        conn.execute(
            "INSERT OR IGNORE INTO categories (name, created_at) VALUES (?1, ?2)",
            params![category, now],
        )?;

        let id = if let Some(existing_id) = req.id {
            let prev_stock: f64 = conn
                .query_row(
                    "SELECT stock_qty FROM products WHERE id = ?1",
                    params![existing_id],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| PosError::NotFound("Product not found".into()))?;
            let dup: i64 = conn.query_row(
                "SELECT COUNT(*) FROM products WHERE sku = ?1 AND id != ?2",
                params![sku, existing_id],
                |r| r.get(0),
            )?;
            if dup > 0 {
                return Err(PosError::Conflict(format!("SKU '{}' already exists", sku)));
            }

            conn.execute(
                "UPDATE products
                 SET sku = ?1, barcode = ?2, name = ?3, category = ?4, hsn_code = ?5,
                     unit = ?6, price_paise = ?7, cost_paise = ?8, gst_rate_bps = ?9,
                     stock_qty = ?10, low_stock_threshold = ?11, active = ?12, updated_at = ?13
                 WHERE id = ?14",
                params![
                    sku,
                    req.barcode.trim(),
                    name,
                    category,
                    req.hsn_code.trim(),
                    unit,
                    req.price_paise,
                    req.cost_paise.max(0),
                    req.gst_rate_bps.clamp(0, 2800),
                    stock_qty,
                    req.low_stock_threshold.max(0.0),
                    if req.active { 1 } else { 0 },
                    now,
                    existing_id
                ],
            )?;
            let delta = ((stock_qty - prev_stock) * 1000.0).round() / 1000.0;
            if delta.abs() > 1e-6 {
                conn.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Product Edit', '', ?3, ?4)",
                    params![existing_id, delta, admin.display_name, now],
                )?;
            }
            existing_id
        } else {
            let dup: i64 = conn.query_row(
                "SELECT COUNT(*) FROM products WHERE sku = ?1",
                params![sku],
                |r| r.get(0),
            )?;
            if dup > 0 {
                return Err(PosError::Conflict(format!("SKU '{}' already exists", sku)));
            }
            conn.execute(
                "INSERT INTO products (sku, barcode, name, category, hsn_code, unit, price_paise, cost_paise,
                                       gst_rate_bps, stock_qty, low_stock_threshold, active, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                params![
                    sku,
                    req.barcode.trim(),
                    name,
                    category,
                    req.hsn_code.trim(),
                    unit,
                    req.price_paise,
                    req.cost_paise.max(0),
                    req.gst_rate_bps.clamp(0, 2800),
                    stock_qty,
                    req.low_stock_threshold.max(0.0),
                    if req.active { 1 } else { 0 },
                    now
                ],
            )?;
            let new_id = conn.last_insert_rowid();
            if stock_qty.abs() > 1e-6 {
                conn.execute(
                    "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                     VALUES (?1, ?2, 'Opening Stock', '', ?3, ?4)",
                    params![new_id, stock_qty, admin.display_name, now],
                )?;
            }
            new_id
        };

        self.persist(&conn)?;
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
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let affected = conn.execute(
            "UPDATE products SET active = 0, updated_at = ?1 WHERE id = ?2",
            params![Self::now_str(), product_id],
        )?;
        if affected == 0 {
            return Err(PosError::NotFound("Product not found".into()));
        }
        self.persist(&conn)?;
        Ok(())
    }

    pub fn adjust_stock(&self, token: &str, req: StockAdjustmentRequest) -> PosResult<Product> {
        let conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        if !req.delta_qty.is_finite() || req.delta_qty.abs() < 1e-6 {
            return Err(PosError::Validation("Quantity adjustment cannot be zero".into()));
        }
        let (pname, cur_stock): (String, f64) = conn
            .query_row(
                "SELECT name, stock_qty FROM products WHERE id = ?1",
                params![req.product_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Product not found".into()))?;
        let new_stock = ((cur_stock + req.delta_qty) * 1000.0).round() / 1000.0;
        if !settings.allow_negative_stock && new_stock < -1e-6 {
            return Err(PosError::Validation(format!(
                "Stock for '{}' cannot go below zero (current: {}, change: {})",
                pname, cur_stock, req.delta_qty
            )));
        }
        let reason = if req.reason.trim().is_empty() {
            "Manual Adjustment"
        } else {
            req.reason.trim()
        };
        let now = Self::now_str();
        let affected = conn.execute(
            "UPDATE products SET stock_qty = ROUND(stock_qty + ?1, 3), updated_at = ?2 WHERE id = ?3",
            params![req.delta_qty, now, req.product_id],
        )?;
        if affected == 0 {
            return Err(PosError::NotFound("Product not found".into()));
        }
        conn.execute(
            "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                req.product_id,
                req.delta_qty,
                reason,
                req.ref_no.trim(),
                admin.display_name,
                now
            ],
        )?;
        self.persist(&conn)?;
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

    pub fn list_stock_movements(&self, token: &str, limit: i64) -> PosResult<Vec<StockMovement>> {
        let conn = self.lock();
        let _admin = Self::require_admin(&conn, token)?;
        let mut stmt = conn.prepare(
            "SELECT m.id, m.product_id, p.name, p.sku, m.delta_qty, m.reason, m.ref_no, m.user_name, m.created_at
             FROM stock_movements m
             JOIN products p ON p.id = m.product_id
             ORDER BY m.id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.clamp(1, 500)], |r| {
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
        let conn = self.lock();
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
                Ok(v) if v.is_finite() && v >= 0.0 => v,
                _ => {
                    result.skipped += 1;
                    result.errors.push(format!("Row {}: invalid price", line));
                    continue;
                }
            };
            let price_paise = (price_inr * 100.0).round() as i64;

            let parsed_cost: Option<i64> = if has_val(cost_i) {
                match field(cost_i).parse::<f64>() {
                    Ok(v) if v.is_finite() && v >= 0.0 => Some((v * 100.0).round() as i64),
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
                    Ok(v) if v.is_finite() && (0.0..=28.0).contains(&v) => {
                        Some((v * 100.0).round() as i32)
                    }
                    _ => {
                        result.skipped += 1;
                        result.errors.push(format!(
                            "Row {}: invalid GST percent '{}' (use number 0-28)",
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
                    Ok(v) if v.is_finite() => {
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
                    Ok(v) if v.is_finite() && v >= 0.0 => Some(v),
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

            let existing_row: Option<(i64, String, String, String, String, i64, i32, f64, f64, i64)> = tx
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
                if stock_qty.abs() > 1e-6 {
                    tx.execute(
                        "INSERT INTO stock_movements (product_id, delta_qty, reason, ref_no, user_name, created_at)
                         VALUES (?1, ?2, 'CSV Import', '', ?3, ?4)",
                        params![pid, stock_qty, admin.display_name, now],
                    )?;
                }
                result.inserted += 1;
            }
        }
        tx.commit()?;
        self.persist(&conn)?;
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
        })
    }

    pub fn list_customers(&self, token: &str, search: Option<&str>) -> PosResult<Vec<Customer>> {
        let conn = self.lock();
        let _user = Self::require_user(&conn, token)?;
        let (sql, args) = if let Some(q) = search.filter(|s| !s.trim().is_empty()) {
            let pat = format!("%{}%", q.trim());
            (
                "SELECT c.id, c.name, c.phone, c.email, c.gstin, c.state_code, c.address,
                        c.loyalty_points, c.total_spent_paise,
                        COALESCE((SELECT SUM(s.balance_due_paise) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0), 0),
                        COALESCE((SELECT COUNT(*) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0), 0),
                        c.created_at
                 FROM customers c
                 WHERE c.name LIKE ?1 OR c.phone LIKE ?1 OR c.gstin LIKE ?1 OR c.email LIKE ?1
                 ORDER BY c.name ASC",
                vec![pat],
            )
        } else {
            (
                "SELECT c.id, c.name, c.phone, c.email, c.gstin, c.state_code, c.address,
                        c.loyalty_points, c.total_spent_paise,
                        COALESCE((SELECT SUM(s.balance_due_paise) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0), 0),
                        COALESCE((SELECT COUNT(*) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0), 0),
                        c.created_at
                 FROM customers c ORDER BY c.name ASC",
                vec![],
            )
        };
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), Self::row_to_customer)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_customer_detail(&self, token: &str, customer_id: i64) -> PosResult<CustomerDetail> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let customer = conn
            .query_row(
                "SELECT c.id, c.name, c.phone, c.email, c.gstin, c.state_code, c.address,
                        c.loyalty_points, c.total_spent_paise,
                        COALESCE((SELECT SUM(s.balance_due_paise) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0), 0),
                        COALESCE((SELECT COUNT(*) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0), 0),
                        c.created_at
                 FROM customers c WHERE c.id = ?1",
                params![customer_id],
                Self::row_to_customer,
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Customer not found".into()))?;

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
                    sp.amount_paise, sp.payment_method, sp.paid_at, sp.notes,
                    sp.created_by, sp.created_at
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
                    paid_at: r.get(6)?,
                    notes: r.get(7)?,
                    created_by: r.get(8)?,
                    created_at: r.get(9)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut total_bills: i64 = 0;
        let mut total_spent_paise: i64 = 0;
        let mut total_paid_paise: i64 = 0;
        let mut total_due_paise: i64 = 0;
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
        })
    }

    pub fn upsert_customer(&self, token: &str, req: UpsertCustomerRequest) -> PosResult<Customer> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let name = req.name.trim().to_string();
        if name.is_empty() {
            return Err(PosError::Validation("Customer name is required".into()));
        }
        let gstin = Self::validate_gstin(&req.gstin)?;
        let state_code = Self::validate_state_code(&req.state_code)?;
        let now = Self::now_str();
        let is_edit = req.id.is_some();
        let id = if let Some(cid) = req.id {
            let affected = conn.execute(
                "UPDATE customers SET name=?1, phone=?2, email=?3, gstin=?4, state_code=?5, address=?6 WHERE id=?7",
                params![
                    name,
                    req.phone.trim(),
                    req.email.trim(),
                    gstin,
                    state_code,
                    req.address.trim(),
                    cid
                ],
            )?;
            if affected == 0 {
                return Err(PosError::NotFound("Customer not found".into()));
            }
            cid
        } else {
            conn.execute(
                "INSERT INTO customers (name, phone, email, gstin, state_code, address, loyalty_points, total_spent_paise, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7)",
                params![
                    name,
                    req.phone.trim(),
                    req.email.trim(),
                    gstin,
                    state_code,
                    req.address.trim(),
                    now
                ],
            )?;
            conn.last_insert_rowid()
        };
        Self::log_activity(
            &conn,
            Some(user.id),
            &user.username,
            user.role.as_str(),
            if is_edit { "CUSTOMER_UPDATE" } else { "CUSTOMER_CREATE" },
            "customer",
            &id.to_string(),
            &format!("{} customer '{}'", if is_edit { "Updated" } else { "Created" }, name),
        );
        self.persist(&conn)?;
        conn.query_row(
            "SELECT c.id, c.name, c.phone, c.email, c.gstin, c.state_code, c.address,
                    c.loyalty_points, c.total_spent_paise,
                    COALESCE((SELECT SUM(s.balance_due_paise) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0), 0),
                    COALESCE((SELECT COUNT(*) FROM sales s WHERE s.customer_id = c.id AND s.status = 'completed' AND s.balance_due_paise > 0), 0),
                    c.created_at
             FROM customers c WHERE c.id = ?1",
            params![id],
            Self::row_to_customer,
        )
        .map_err(Into::into)
    }

    pub fn delete_customer(&self, token: &str, customer_id: i64) -> PosResult<()> {
        let conn = self.lock();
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
        let name: String = conn
            .query_row("SELECT name FROM customers WHERE id = ?1", params![customer_id], |r| r.get(0))
            .unwrap_or_default();
        let affected = conn.execute("DELETE FROM customers WHERE id = ?1", params![customer_id])?;
        if affected == 0 {
            return Err(PosError::NotFound("Customer not found".into()));
        }
        Self::log_activity(
            &conn,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "CUSTOMER_DELETE",
            "customer",
            &customer_id.to_string(),
            &format!("Deleted customer '{}'", name),
        );
        self.persist(&conn)?;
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
        let pricing_lines: Vec<PricingLine<'_>> = items
            .iter()
            .zip(products.iter())
            .map(|(inp, prod)| PricingLine {
                product: prod,
                qty: inp.qty,
                unit_price_paise: inp.unit_price_paise.unwrap_or(prod.price_paise),
                line_discount_paise: inp.line_discount_paise,
            })
            .collect();
        let quote = compute_quote(
            &pricing_lines,
            supply_type,
            discount_type,
            discount_value,
            tax_inclusive,
            settings.round_off,
        )?;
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

    fn next_invoice_no(conn: &Connection, prefix: &str) -> PosResult<String> {
        let year = Local::now().format("%Y").to_string();
        let clean_prefix = if prefix.trim().is_empty() {
            "INV"
        } else {
            prefix.trim()
        };
        let stem = format!("{}-{}-", clean_prefix, year);
        let pattern = format!("{}%", Self::escape_like(&stem));
        let start_idx = stem.len() as i64 + 1;
        let last_seq: i64 = conn.query_row(
            "SELECT COALESCE(MAX(CAST(SUBSTR(invoice_no, ?1) AS INTEGER)), 0)
             FROM sales WHERE invoice_no LIKE ?2 ESCAPE '\\'",
            params![start_idx, pattern],
            |r| r.get(0),
        )?;
        Ok(format!("{}{:04}", stem, last_seq + 1))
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

    /// Resolves payment amounts and returns:
    /// (method, cash_p, upi_p, card_p, tendered_p, change_p, paid_amount_p, balance_due_p, payment_status)
    fn resolve_payment_amounts(
        payment_method: &str,
        total: i64,
        cash_paise: i64,
        upi_paise: i64,
        card_paise: i64,
        tendered_paise: i64,
    ) -> PosResult<(String, i64, i64, i64, i64, i64, i64, i64, String)> {
        let method = payment_method.trim().to_ascii_lowercase();
        let (c, u, cd, tend, chg, paid, bal, pstatus) = match method.as_str() {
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
                (total, 0, 0, tend, tend - total, total, 0, "paid")
            }
            "upi" => (0, total, 0, total, 0, total, 0, "paid"),
            "card" => (0, 0, total, total, 0, total, 0, "paid"),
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
                        "Split payments ({:.2}) must equal grand total ({:.2})",
                        sum as f64 / 100.0,
                        total as f64 / 100.0
                    )));
                }
                (cash_paise, upi_paise, card_paise, total, 0, total, 0, "paid")
            }
            "credit" => {
                if total <= 0 {
                    return Err(PosError::Validation(
                        "Credit bill total must be greater than zero".into(),
                    ));
                }
                (0, 0, 0, 0, 0, 0, total, "unpaid")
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
                (cash_paise, upi_paise, card_paise, paid, 0, paid, total - paid, "partial")
            }
            _ => {
                return Err(PosError::Validation(
                    "Invalid payment method (use cash, upi, card, split, partial, or credit)".into(),
                ));
            }
        };
        Ok((method, c, u, cd, tend, chg, paid, bal, pstatus.to_string()))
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
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let settings = Self::load_settings(&conn)?;

        let (effective_created_at, is_backdated) =
            Self::resolve_invoice_timestamp(req.invoice_date.as_deref())?;
        if is_backdated && !user.role.is_admin_or_above() {
            return Err(PosError::Forbidden(
                "Only Store Admin or Super Admin can create backdated invoices".into(),
            ));
        }

        let (quote, products) = Self::build_quote_internal(
            &conn,
            &req.items,
            &req.supply_type,
            &req.discount_type,
            req.discount_value,
            req.tax_inclusive,
        )?;
        Self::ensure_price_override_allowed(&user, &req.items, &products)?;
        Self::ensure_stock_available(&settings, &req.items, &products, &HashMap::new())?;

        let total = quote.grand_total_paise;
        let (method, cash_p, upi_p, card_p, tendered_p, change_p, paid_p, bal_p, pay_status) =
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
            let tag = format!("[Backdated: {}]", &effective_created_at[..10]);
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
                cashier_id, cashier_name, supply_type, tax_inclusive,
                subtotal_paise, discount_paise, taxable_paise,
                cgst_paise, sgst_paise, igst_paise, total_tax_paise,
                round_off_paise, grand_total_paise,
                payment_method, cash_paise, upi_paise, card_paise, tendered_paise, change_paise,
                paid_amount_paise, balance_due_paise, payment_status,
                discount_type, discount_value, notes, status, created_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12,
                ?13, ?14, ?15, ?16,
                ?17, ?18,
                ?19, ?20, ?21, ?22, ?23, ?24,
                ?25, ?26, ?27,
                ?28, ?29, ?30, 'completed', ?31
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
                tendered_p,
                change_p,
                paid_p,
                bal_p,
                pay_status,
                req.discount_type.as_str(),
                stored_discount_value,
                bill_notes,
                effective_created_at
            ],
        )?;
        let sale_id = tx.last_insert_rowid();

        // Record initial installment payments for credit/partial or cash-flow tracking
        let paid_date = &effective_created_at[..10];
        if cash_p > 0 {
            tx.execute(
                "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                 VALUES (?1, ?2, ?3, 'cash', ?4, 'Initial bill payment', ?5, ?6)",
                params![sale_id, req.customer_id, cash_p, paid_date, user.display_name, now],
            )?;
        }
        if upi_p > 0 {
            tx.execute(
                "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                 VALUES (?1, ?2, ?3, 'upi', ?4, 'Initial bill payment', ?5, ?6)",
                params![sale_id, req.customer_id, upi_p, paid_date, user.display_name, now],
            )?;
        }
        if card_p > 0 {
            tx.execute(
                "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                 VALUES (?1, ?2, ?3, 'card', ?4, 'Initial bill payment', ?5, ?6)",
                params![sale_id, req.customer_id, card_p, paid_date, user.display_name, now],
            )?;
        }

        for line in &quote.lines {
            tx.execute(
                "INSERT INTO sale_items (
                    sale_id, product_id, sku, name, hsn_code, unit, qty,
                    unit_price_paise, line_discount_paise, raw_line_discount_paise,
                    bill_discount_share_paise, gst_rate_bps,
                    taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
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
                    line.total_paise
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
            // 1 loyalty point per Rs. 100 spent
            let pts = (total / 10_000).max(0);
            tx.execute(
                "UPDATE customers SET total_spent_paise = total_spent_paise + ?1, loyalty_points = loyalty_points + ?2 WHERE id = ?3",
                params![total, pts, cid],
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
                "Created invoice {} total=Rs.{:.2} paid=Rs.{:.2} due=Rs.{:.2} method={} date={}",
                invoice_no,
                total as f64 / 100.0,
                paid_p as f64 / 100.0,
                bal_p as f64 / 100.0,
                method,
                &effective_created_at[..10]
            ),
        );

        tx.commit()?;
        self.persist(&conn)?;
        Self::fetch_sale_by_id(&conn, sale_id)
    }

    fn fetch_sale_by_id(conn: &Connection, sale_id: i64) -> PosResult<SaleRecord> {
        let mut sale = conn
            .query_row(
                "SELECT id, invoice_no, customer_id, customer_name, customer_phone, customer_gstin,
                        cashier_id, cashier_name, supply_type, tax_inclusive,
                        subtotal_paise, discount_paise, taxable_paise,
                        cgst_paise, sgst_paise, igst_paise, total_tax_paise,
                        round_off_paise, grand_total_paise,
                        payment_method, cash_paise, upi_paise, card_paise, tendered_paise, change_paise,
                        discount_type, discount_value, notes, status,
                        credit_note_no, refunded_at, refunded_by, refund_method,
                        COALESCE(paid_amount_paise, grand_total_paise),
                        COALESCE(balance_due_paise, 0),
                        COALESCE(payment_status, 'paid'),
                        created_at
                 FROM sales WHERE id = ?1",
                params![sale_id],
                |r| {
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
                        tendered_paise: r.get(23)?,
                        change_paise: r.get(24)?,
                        discount_type: DiscountType::from_db(&r.get::<_, String>(25)?),
                        discount_value: r.get(26)?,
                        notes: r.get(27)?,
                        status: r.get(28)?,
                        credit_note_no: r.get(29)?,
                        refunded_at: r.get(30)?,
                        refunded_by: r.get(31)?,
                        refund_method: r.get(32)?,
                        paid_amount_paise: r.get(33)?,
                        balance_due_paise: r.get(34)?,
                        payment_status: r.get(35)?,
                        created_at: r.get(36)?,
                        items: Vec::new(),
                        hsn_summary: Vec::new(),
                    })
                },
            )
            .optional()?
            .ok_or_else(|| PosError::NotFound("Sale not found".into()))?;

        let mut stmt = conn.prepare(
            "SELECT id, product_id, sku, name, hsn_code, unit, qty, unit_price_paise,
                    line_discount_paise, COALESCE(raw_line_discount_paise, 0),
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
                    unit_price_paise: r.get(7)?,
                    line_discount_paise: r.get(8)?,
                    raw_line_discount_paise: r.get(9)?,
                    bill_discount_share_paise: r.get(10)?,
                    gst_rate_bps: r.get(11)?,
                    taxable_paise: r.get(12)?,
                    cgst_paise: r.get(13)?,
                    sgst_paise: r.get(14)?,
                    igst_paise: r.get(15)?,
                    total_paise: r.get(16)?,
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
        diff >= 0 && diff <= 3600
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
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        let existing = Self::fetch_sale_by_id(&conn, req.id)?;
        if existing.status != "completed" {
            return Err(PosError::Conflict("Only completed bills can be edited".into()));
        }
        Self::ensure_sale_access(&user, &existing, "edit")?;

        let (quote, products) = Self::build_quote_internal(
            &conn,
            &req.items,
            &req.supply_type,
            &req.discount_type,
            req.discount_value,
            req.tax_inclusive,
        )?;
        Self::ensure_price_override_allowed(&user, &req.items, &products)?;
        let mut credited_back: HashMap<i64, f64> = HashMap::new();
        for old_it in &existing.items {
            if let Some(pid) = old_it.product_id {
                *credited_back.entry(pid).or_insert(0.0) += old_it.qty;
            }
        }
        Self::ensure_stock_available(&settings, &req.items, &products, &credited_back)?;

        let total = quote.grand_total_paise;
        let (method, cash_p, upi_p, card_p, tendered_p, change_p, paid_p, bal_p, pay_status) =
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

        // Reverse old bill stock & customer points atomically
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
            let old_pts = (existing.grand_total_paise / 10_000).max(0);
            tx.execute(
                "UPDATE customers
                 SET total_spent_paise = MAX(0, total_spent_paise - ?1),
                     loyalty_points = MAX(0, loyalty_points - ?2)
                 WHERE id = ?3",
                params![existing.grand_total_paise, old_pts, old_cid],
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
                supply_type=?5, tax_inclusive=?6,
                subtotal_paise=?7, discount_paise=?8, taxable_paise=?9,
                cgst_paise=?10, sgst_paise=?11, igst_paise=?12, total_tax_paise=?13,
                round_off_paise=?14, grand_total_paise=?15,
                payment_method=?16, cash_paise=?17, upi_paise=?18, card_paise=?19,
                tendered_paise=?20, change_paise=?21,
                paid_amount_paise=?22, balance_due_paise=?23, payment_status=?24,
                discount_type=?25, discount_value=?26, notes=?27
             WHERE id=?28",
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
                tendered_p,
                change_p,
                paid_p,
                bal_p,
                pay_status,
                req.discount_type.as_str(),
                stored_discount_value,
                updated_notes,
                req.id
            ],
        )?;

        tx.execute("DELETE FROM sale_items WHERE sale_id = ?1", params![req.id])?;

        for line in &quote.lines {
            tx.execute(
                "INSERT INTO sale_items (
                    sale_id, product_id, sku, name, hsn_code, unit, qty,
                    unit_price_paise, line_discount_paise, raw_line_discount_paise,
                    bill_discount_share_paise, gst_rate_bps,
                    taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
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
                    line.total_paise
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
            let pts = (total / 10_000).max(0);
            tx.execute(
                "UPDATE customers SET total_spent_paise = total_spent_paise + ?1, loyalty_points = loyalty_points + ?2 WHERE id = ?3",
                params![total, pts, cid],
            )?;
        }

        // Sync initial sale_payments rows if bill had no separate installment payments beyond creation
        let existing_pay_count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM sale_payments WHERE sale_id = ?1",
                params![req.id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if existing_pay_count <= 1 {
            let _ = tx.execute("DELETE FROM sale_payments WHERE sale_id = ?1", params![req.id]);
            let paid_date = existing.created_at.chars().take(10).collect::<String>();
            if cash_p > 0 {
                let _ = tx.execute(
                    "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                     VALUES (?1, ?2, ?3, 'cash', ?4, 'Updated bill payment', ?5, ?6)",
                    params![req.id, req.customer_id, cash_p, paid_date, user.display_name, now],
                );
            }
            if upi_p > 0 {
                let _ = tx.execute(
                    "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                     VALUES (?1, ?2, ?3, 'upi', ?4, 'Updated bill payment', ?5, ?6)",
                    params![req.id, req.customer_id, upi_p, paid_date, user.display_name, now],
                );
            }
            if card_p > 0 {
                let _ = tx.execute(
                    "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                     VALUES (?1, ?2, ?3, 'card', ?4, 'Updated bill payment', ?5, ?6)",
                    params![req.id, req.customer_id, card_p, paid_date, user.display_name, now],
                );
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
            &format!("Edited invoice {} new_total=Rs.{:.2}", existing.invoice_no, total as f64 / 100.0),
        );

        tx.commit()?;
        self.persist(&conn)?;
        Self::fetch_sale_by_id(&conn, req.id)
    }

    pub fn refund_sale(
        &self,
        token: &str,
        sale_id: i64,
        reason: &str,
        admin_password: Option<&str>,
    ) -> PosResult<SaleRecord> {
        let conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
        if settings.require_refund_password {
            let pw = admin_password.unwrap_or("");
            if pw.is_empty() {
                return Err(PosError::Forbidden(
                    "Administrator password is required to refund a bill".into(),
                ));
            }
            let pw_hash: String = conn.query_row(
                "SELECT password_hash FROM users WHERE id = ?1",
                params![admin.id],
                |r| r.get(0),
            )?;
            if !verify_password(pw, &pw_hash) {
                return Err(PosError::Forbidden("Invalid administrator password".into()));
            }
        }
        let sale = Self::fetch_sale_by_id(&conn, sale_id)?;
        if sale.status == "refunded" {
            return Err(PosError::Conflict("Invoice is already refunded".into()));
        }
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        let credit_note_no = Self::next_credit_note_no(&tx)?;
        let refund_method = sale.payment_method.clone();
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
            "UPDATE sales SET status = 'refunded', balance_due_paise = 0, payment_status = 'refunded', notes = ?1, credit_note_no = ?2, refunded_at = ?3, refunded_by = ?4, refund_method = ?5 WHERE id = ?6",
            params![new_notes, credit_note_no, now, admin.display_name, refund_method, sale_id],
        )?;
        tx.execute(
            "INSERT INTO credit_notes (credit_note_no, sale_id, invoice_no, refund_amount_paise, refund_tax_paise, refund_method, reason, refunded_by, refunded_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                credit_note_no,
                sale_id,
                sale.invoice_no,
                sale.grand_total_paise,
                sale.total_tax_paise,
                refund_method,
                reason.trim(),
                admin.display_name,
                now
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
                     VALUES (?1, ?2, 'Refund Restore', ?3, ?4, ?5)",
                    params![pid, item.qty, credit_note_no, admin.display_name, now],
                )?;
            }
        }
        if let Some(cid) = sale.customer_id {
            let pts = (sale.grand_total_paise / 10_000).max(0);
            tx.execute(
                "UPDATE customers
                 SET total_spent_paise = MAX(0, total_spent_paise - ?1),
                     loyalty_points = MAX(0, loyalty_points - ?2)
                 WHERE id = ?3",
                params![sale.grand_total_paise, pts, cid],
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
            &format!("Refunded {} (credit note {}, reason={})", sale.invoice_no, credit_note_no, reason.trim()),
        );
        tx.commit()?;
        self.persist(&conn)?;
        Self::fetch_sale_by_id(&conn, sale_id)
    }

    pub fn record_sale_payment(
        &self,
        token: &str,
        req: RecordSalePaymentRequest,
    ) -> PosResult<SaleRecord> {
        let conn = self.lock();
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
        let paid_at = if req.paid_at.trim().is_empty() {
            Self::today_str()
        } else {
            Self::validate_iso_date(&req.paid_at)?
        };
        let sale = Self::fetch_sale_by_id(&conn, req.sale_id)?;
        if sale.status != "completed" {
            return Err(PosError::Conflict(
                "Payments can only be recorded for active (non-refunded) bills".into(),
            ));
        }
        if sale.balance_due_paise <= 0 {
            return Err(PosError::Conflict("This bill is already fully paid".into()));
        }
        if req.amount_paise > sale.balance_due_paise {
            return Err(PosError::Validation(format!(
                "Payment (Rs.{:.2}) exceeds remaining balance (Rs.{:.2})",
                req.amount_paise as f64 / 100.0,
                sale.balance_due_paise as f64 / 100.0
            )));
        }
        let new_paid = sale.paid_amount_paise + req.amount_paise;
        let new_bal = (sale.grand_total_paise - new_paid).max(0);
        let new_status = if new_bal == 0 { "paid" } else { "partial" };
        let (dc, du, dcd) = match method.as_str() {
            "cash" => (req.amount_paise, 0, 0),
            "upi" | "bank" => (0, req.amount_paise, 0),
            "card" => (0, 0, req.amount_paise),
            _ => (0, 0, 0),
        };
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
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
        tx.execute(
            "UPDATE sales SET
                cash_paise = cash_paise + ?1,
                upi_paise = upi_paise + ?2,
                card_paise = card_paise + ?3,
                tendered_paise = tendered_paise + ?4,
                paid_amount_paise = ?5,
                balance_due_paise = ?6,
                payment_status = ?7
             WHERE id = ?8",
            params![dc, du, dcd, req.amount_paise, new_paid, new_bal, new_status, sale.id],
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
                "Collected installment Rs.{:.2} via {} for {} (remaining=Rs.{:.2})",
                req.amount_paise as f64 / 100.0,
                method,
                sale.invoice_no,
                new_bal as f64 / 100.0
            ),
        );
        tx.commit()?;
        self.persist(&conn)?;
        Self::fetch_sale_by_id(&conn, sale.id)
    }

    pub fn list_sale_payments(&self, token: &str, sale_id: i64) -> PosResult<Vec<SalePayment>> {
        let conn = self.lock();
        let user = Self::require_user(&conn, token)?;
        let sale = Self::fetch_sale_by_id(&conn, sale_id)?;
        Self::ensure_sale_access(&user, &sale, "view")?;
        let mut stmt = conn.prepare(
            "SELECT sp.id, sp.sale_id, ?2, sp.customer_id,
                    sp.amount_paise, sp.payment_method, sp.paid_at, sp.notes,
                    sp.created_by, sp.created_at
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
                paid_at: r.get(6)?,
                notes: r.get(7)?,
                created_by: r.get(8)?,
                created_at: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn repurchase_sale(
        &self,
        token: &str,
        req: RepurchaseSaleRequest,
    ) -> PosResult<SaleRecord> {
        let conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let settings = Self::load_settings(&conn)?;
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
        )?;
        Self::ensure_stock_available(&settings, &items, &products, &HashMap::new())?;

        let (cust_name, cust_phone, cust_gstin) = if existing.customer_id.is_some() {
            Self::resolve_customer_snapshot(&conn, existing.customer_id)
                .unwrap_or((existing.customer_name.clone(), existing.customer_phone.clone(), existing.customer_gstin.clone()))
        } else {
            (existing.customer_name.clone(), existing.customer_phone.clone(), existing.customer_gstin.clone())
        };

        let total = quote.grand_total_paise;
        let (method, cash_p, upi_p, card_p, tendered_p, change_p, paid_p, bal_p, pay_status) =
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
                payment_method, cash_paise, upi_paise, card_paise, tendered_paise, change_paise,
                paid_amount_paise, balance_due_paise, payment_status,
                discount_type, discount_value, notes, status, repurchased_from_id, created_at
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9,
                ?10, ?11, ?12,
                ?13, ?14, ?15, ?16,
                ?17, ?18,
                ?19, ?20, ?21, ?22, ?23, ?24,
                ?25, ?26, ?27,
                ?28, ?29, ?30, 'completed', ?31, ?32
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
                tendered_p,
                change_p,
                paid_p,
                bal_p,
                pay_status,
                existing.discount_type.as_str(),
                existing.discount_value,
                notes,
                existing.id,
                now
            ],
        )?;
        let new_sale_id = tx.last_insert_rowid();

        if cash_p > 0 {
            tx.execute(
                "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                 VALUES (?1, ?2, ?3, 'cash', ?4, 'Repurchase payment', ?5, ?6)",
                params![new_sale_id, existing.customer_id, cash_p, paid_date, admin.display_name, now],
            )?;
        }
        if upi_p > 0 {
            tx.execute(
                "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                 VALUES (?1, ?2, ?3, 'upi', ?4, 'Repurchase payment', ?5, ?6)",
                params![new_sale_id, existing.customer_id, upi_p, paid_date, admin.display_name, now],
            )?;
        }
        if card_p > 0 {
            tx.execute(
                "INSERT INTO sale_payments (sale_id, customer_id, amount_paise, payment_method, paid_at, notes, created_by, created_at)
                 VALUES (?1, ?2, ?3, 'card', ?4, 'Repurchase payment', ?5, ?6)",
                params![new_sale_id, existing.customer_id, card_p, paid_date, admin.display_name, now],
            )?;
        }

        for line in &quote.lines {
            tx.execute(
                "INSERT INTO sale_items (
                    sale_id, product_id, sku, name, hsn_code, unit, qty,
                    unit_price_paise, line_discount_paise, raw_line_discount_paise,
                    bill_discount_share_paise, gst_rate_bps,
                    taxable_paise, cgst_paise, sgst_paise, igst_paise, total_paise
                ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17)",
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
                    line.total_paise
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
            let pts = (total / 10_000).max(0);
            tx.execute(
                "UPDATE customers SET total_spent_paise = total_spent_paise + ?1, loyalty_points = loyalty_points + ?2 WHERE id = ?3",
                params![total, pts, cid],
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
        self.persist(&conn)?;
        Self::fetch_sale_by_id(&conn, new_sale_id)
    }

    pub fn export_sales_csv(
        &self,
        token: &str,
        from_date: Option<&str>,
        to_date: Option<&str>,
    ) -> PosResult<String> {
        let sales = self.list_sales(token, None, from_date, to_date, 50_000)?;
        let conn = self.lock();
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
        for s in sales {
            let full = Self::fetch_sale_by_id(&conn, s.id)?;
            wtr.write_record([
                Self::csv_safe(full.invoice_no),
                full.created_at,
                Self::csv_safe(full.customer_name),
                Self::csv_safe(full.customer_gstin),
                Self::csv_safe(full.cashier_name),
                full.status,
                full.credit_note_no.unwrap_or_default(),
                full.refunded_at.unwrap_or_default(),
                full.payment_method,
                format!("{:.2}", full.taxable_paise as f64 / 100.0),
                format!("{:.2}", full.cgst_paise as f64 / 100.0),
                format!("{:.2}", full.sgst_paise as f64 / 100.0),
                format!("{:.2}", full.igst_paise as f64 / 100.0),
                format!("{:.2}", full.total_tax_paise as f64 / 100.0),
                format!("{:.2}", full.discount_paise as f64 / 100.0),
                format!("{:.2}", full.round_off_paise as f64 / 100.0),
                format!("{:.2}", full.grand_total_paise as f64 / 100.0),
            ])?;
        }
        let bytes = wtr.into_inner().map_err(|e| PosError::Validation(e.to_string()))?;
        String::from_utf8(bytes).map_err(|e| PosError::Validation(e.to_string()))
    }

    // -------------------------------------------------------------------------
    // Hold / Park Bills
    // -------------------------------------------------------------------------

    pub fn hold_bill(&self, token: &str, req: HoldBillRequest) -> PosResult<HeldBill> {
        let conn = self.lock();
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
        )?;
        Self::ensure_price_override_allowed(&user, &req.items, &products)?;
        let (cust_name, _, _) = Self::resolve_customer_snapshot(&conn, req.customer_id)?;
        let stored_discount_value = match req.discount_type {
            DiscountType::None => 0.0,
            DiscountType::Flat => quote.bill_discount_paise as f64 / 100.0,
            DiscountType::Percent => req.discount_value,
        };
        let prev_seq: i64 = conn
            .query_row(
                "SELECT CAST(value AS INTEGER) FROM settings WHERE key = 'hold_seq'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let max_id: i64 =
            conn.query_row("SELECT COALESCE(MAX(id), 0) FROM held_bills", [], |r| r.get(0))?;
        let next_seq = prev_seq.max(max_id) + 1;
        let hold_code = format!("HOLD-{:03}", next_seq);
        let label = if req.label.trim().is_empty() {
            format!("Parked Bill #{}", next_seq)
        } else {
            req.label.trim().to_string()
        };
        let cart_json = serde_json::to_string(&req.items)?;
        let now = Self::now_str();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('hold_seq', ?1)",
            params![next_seq.to_string()],
        )?;
        tx.execute(
            "INSERT INTO held_bills (hold_code, label, customer_id, cart_json, discount_type, discount_value, supply_type, tax_inclusive, notes, cashier_id, cashier_name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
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
                now
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        self.persist(&conn)?;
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
                    h.cashier_name, h.created_at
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
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut out = Vec::with_capacity(rows.len());
        for (id, code, label, cid, cname, json, dt, dv, st, tax_inc, notes, cashier, created) in rows {
            let items: Vec<CartLineInput> = serde_json::from_str(&json).unwrap_or_default();
            let discount_type = DiscountType::from_db(&dt);
            let supply_type = SupplyType::from_db(&st);
            let (est, unavail) = match Self::build_quote_internal(
                &conn,
                &items,
                &supply_type,
                &discount_type,
                dv,
                Some(tax_inc),
            ) {
                Ok((q, _)) => (q.grand_total_paise, false),
                Err(_) => (0, true),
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
        let conn = self.lock();
        let _user = Self::require_user(&conn, token)?;
        let affected = conn.execute("DELETE FROM held_bills WHERE id = ?1", params![hold_id])?;
        if affected == 0 {
            return Err(PosError::NotFound("Held bill not found".into()));
        }
        self.persist(&conn)?;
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
        if let Some(f) = from_date.filter(|s| !s.trim().is_empty()) {
            sql.push_str(" AND expense_date >= ?");
            args.push(f.trim().to_string());
        }
        if let Some(t) = to_date.filter(|s| !s.trim().is_empty()) {
            sql.push_str(" AND expense_date <= ?");
            args.push(t.trim().to_string());
        }
        if let Some(cat) = category.filter(|s| !s.trim().is_empty() && !s.trim().eq_ignore_ascii_case("all")) {
            sql.push_str(" AND category = ? COLLATE NOCASE");
            args.push(cat.trim().to_string());
        }
        if let Some(q) = search.filter(|s| !s.trim().is_empty()) {
            let pat = format!("%{}%", q.trim());
            sql.push_str(" AND (description LIKE ? OR vendor LIKE ? OR category LIKE ? OR notes LIKE ?)");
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
        let conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;

        let description = req.description.trim().to_string();
        if description.is_empty() {
            return Err(PosError::Validation(
                "Expense description is required".into(),
            ));
        }
        if req.amount_paise <= 0 {
            return Err(PosError::Validation(
                "Expense amount must be greater than zero".into(),
            ));
        }
        let expense_date = if req.expense_date.trim().is_empty() {
            Self::today_str()
        } else {
            Self::validate_iso_date(&req.expense_date)?
        };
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

        let id = if let Some(eid) = req.id {
            let cur_paid: i64 = conn
                .query_row(
                    "SELECT COALESCE(paid_amount_paise, amount_paise) FROM expenses WHERE id = ?1",
                    params![eid],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(|| PosError::NotFound("Expense record not found".into()))?;
            if req.amount_paise < cur_paid {
                return Err(PosError::Validation(format!(
                    "Total bill amount (Rs.{:.2}) cannot be less than already paid installments (Rs.{:.2})",
                    req.amount_paise as f64 / 100.0,
                    cur_paid as f64 / 100.0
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
            conn.execute(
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
            let tx = conn.unchecked_transaction()?;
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
            tx.commit()?;
            new_id
        };

        Self::log_activity(
            &conn,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            if is_edit { "EXPENSE_UPDATE" } else { "EXPENSE_CREATE" },
            "expense",
            &id.to_string(),
            &format!(
                "{} expense '{}' Rs.{:.2} ({})",
                if is_edit { "Updated" } else { "Added" },
                description,
                req.amount_paise as f64 / 100.0,
                category
            ),
        );

        self.persist(&conn)?;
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
        let conn = self.lock();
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
        let paid_at = if req.paid_at.trim().is_empty() {
            Self::today_str()
        } else {
            Self::validate_iso_date(&req.paid_at)?
        };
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
        if exp.balance_due_paise <= 0 {
            return Err(PosError::Conflict("This expense bill is already fully paid".into()));
        }
        if req.amount_paise > exp.balance_due_paise {
            return Err(PosError::Validation(format!(
                "Payment (Rs.{:.2}) exceeds remaining balance (Rs.{:.2})",
                req.amount_paise as f64 / 100.0,
                exp.balance_due_paise as f64 / 100.0
            )));
        }
        let new_paid = exp.paid_amount_paise + req.amount_paise;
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
                "Paid installment Rs.{:.2} via {} for '{}' (remaining=Rs.{:.2})",
                req.amount_paise as f64 / 100.0,
                method,
                exp.description,
                new_bal as f64 / 100.0
            ),
        );
        tx.commit()?;
        self.persist(&conn)?;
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
            "SELECT id, expense_id, amount_paise, payment_method, paid_at, notes, created_by, created_at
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
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn delete_expense(&self, token: &str, expense_id: i64) -> PosResult<()> {
        let conn = self.lock();
        let admin = Self::require_admin(&conn, token)?;
        let desc: String = conn
            .query_row("SELECT description FROM expenses WHERE id = ?1", params![expense_id], |r| r.get(0))
            .unwrap_or_default();
        let affected = conn.execute("DELETE FROM expenses WHERE id = ?1", params![expense_id])?;
        if affected == 0 {
            return Err(PosError::NotFound("Expense record not found".into()));
        }
        Self::log_activity(
            &conn,
            Some(admin.id),
            &admin.username,
            admin.role.as_str(),
            "EXPENSE_DELETE",
            "expense",
            &expense_id.to_string(),
            &format!("Deleted expense '{}'", desc),
        );
        self.persist(&conn)?;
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
        let (today_sales_paise, today_bills, today_tax_paise): (i64, i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(grand_total_paise),0), COUNT(*), COALESCE(SUM(total_tax_paise),0)
             FROM sales WHERE status = 'completed' AND SUBSTR(created_at, 1, 10) = ?1",
            params![today],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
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

        let (
            bill_count,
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
        ): (i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64) = conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(grand_total_paise),0),
                    COALESCE(SUM(discount_paise),0),
                    COALESCE(SUM(taxable_paise),0),
                    COALESCE(SUM(cgst_paise),0),
                    COALESCE(SUM(sgst_paise),0),
                    COALESCE(SUM(igst_paise),0),
                    COALESCE(SUM(total_tax_paise),0),
                    COALESCE(SUM(round_off_paise),0),
                    COALESCE(SUM(cash_paise),0),
                    COALESCE(SUM(upi_paise),0),
                    COALESCE(SUM(card_paise),0)
             FROM sales
             WHERE status = 'completed'
               AND SUBSTR(created_at, 1, 10) BETWEEN ?1 AND ?2",
            params![from, to],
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
                    r.get(10)?,
                    r.get(11)?,
                ))
            },
        )?;

        // Attribute refunds to credit note date when present (CGST s.34),
        // falling back to original sale date for legacy pre-v2 refunded rows.
        let (refund_count, refund_total_paise): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(grand_total_paise),0)
             FROM sales
             WHERE status = 'refunded'
               AND SUBSTR(COALESCE(refunded_at, created_at), 1, 10) BETWEEN ?1 AND ?2",
            params![from, to],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;

        let mut slab_stmt = conn.prepare(
            "SELECT si.gst_rate_bps,
                    COALESCE(SUM(si.taxable_paise),0),
                    COALESCE(SUM(si.cgst_paise),0),
                    COALESCE(SUM(si.sgst_paise),0),
                    COALESCE(SUM(si.igst_paise),0)
             FROM sale_items si
             JOIN sales s ON s.id = si.sale_id
             WHERE s.status = 'completed'
               AND SUBSTR(s.created_at, 1, 10) BETWEEN ?1 AND ?2
             GROUP BY si.gst_rate_bps
             ORDER BY si.gst_rate_bps ASC",
        )?;
        let gst_slabs = slab_stmt
            .query_map(params![from, to], |r| {
                let cgst: i64 = r.get(2)?;
                let sgst: i64 = r.get(3)?;
                let igst: i64 = r.get(4)?;
                Ok(GstSlabReportRow {
                    gst_rate_bps: r.get(0)?,
                    taxable_paise: r.get(1)?,
                    cgst_paise: cgst,
                    sgst_paise: sgst,
                    igst_paise: igst,
                    total_tax_paise: cgst + sgst + igst,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut hsn_stmt = conn.prepare(
            "SELECT CASE WHEN TRIM(si.hsn_code) = '' THEN 'N/A' ELSE TRIM(si.hsn_code) END AS hsn,
                    si.gst_rate_bps,
                    COALESCE(SUM(si.qty),0),
                    COALESCE(SUM(si.taxable_paise),0),
                    COALESCE(SUM(si.cgst_paise),0),
                    COALESCE(SUM(si.sgst_paise),0),
                    COALESCE(SUM(si.igst_paise),0)
             FROM sale_items si
             JOIN sales s ON s.id = si.sale_id
             WHERE s.status = 'completed'
               AND SUBSTR(s.created_at, 1, 10) BETWEEN ?1 AND ?2
             GROUP BY hsn, si.gst_rate_bps
             ORDER BY hsn ASC, si.gst_rate_bps ASC",
        )?;
        let hsn_summary = hsn_stmt
            .query_map(params![from, to], |r| {
                let cgst: i64 = r.get(4)?;
                let sgst: i64 = r.get(5)?;
                let igst: i64 = r.get(6)?;
                Ok(HsnSummaryRow {
                    hsn_code: r.get(0)?,
                    gst_rate_bps: r.get(1)?,
                    total_qty: (r.get::<_, f64>(2)? * 1000.0).round() / 1000.0,
                    taxable_paise: r.get(3)?,
                    cgst_paise: cgst,
                    sgst_paise: sgst,
                    igst_paise: igst,
                    total_tax_paise: cgst + sgst + igst,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut top_stmt = conn.prepare(
            "SELECT si.sku, MAX(si.name), COALESCE(SUM(si.qty),0) AS q, COALESCE(SUM(si.total_paise),0) AS rev
             FROM sale_items si
             JOIN sales s ON s.id = si.sale_id
             WHERE s.status = 'completed'
               AND SUBSTR(s.created_at, 1, 10) BETWEEN ?1 AND ?2
             GROUP BY si.sku
             ORDER BY rev DESC LIMIT 10",
        )?;
        let top_products = top_stmt
            .query_map(params![from, to], |r| {
                Ok(TopProductRow {
                    sku: r.get(0)?,
                    name: r.get(1)?,
                    qty_sold: (r.get::<_, f64>(2)? * 1000.0).round() / 1000.0,
                    revenue_paise: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        let mut daily_stmt = conn.prepare(
            "SELECT SUBSTR(created_at, 1, 10) AS d, COUNT(*), COALESCE(SUM(grand_total_paise),0), COALESCE(SUM(total_tax_paise),0)
             FROM sales
             WHERE status = 'completed'
               AND SUBSTR(created_at, 1, 10) BETWEEN ?1 AND ?2
             GROUP BY d ORDER BY d ASC",
        )?;
        let daily_breakdown = daily_stmt
            .query_map(params![from, to], |r| {
                Ok(DailyBreakdownRow {
                    date: r.get(0)?,
                    bill_count: r.get(1)?,
                    gross_sales_paise: r.get(2)?,
                    tax_paise: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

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
             WHERE SUBSTR(paid_at, 1, 10) BETWEEN ?1 AND ?2",
            params![from, to],
            |r| r.get(0),
        )?;
        let legacy_paid_expenses: i64 = conn.query_row(
            "SELECT COALESCE(SUM(e.paid_amount_paise), 0)
             FROM expenses e
             WHERE e.expense_date BETWEEN ?1 AND ?2
               AND NOT EXISTS (SELECT 1 FROM expense_payments ep WHERE ep.expense_id = e.id)",
            params![from, to],
            |r| r.get(0),
        )?;
        let total_expenses_paise = paid_from_installments + legacy_paid_expenses;
        let pending_expense_due_paise: i64 = conn.query_row(
            "SELECT COALESCE(SUM(balance_due_paise), 0)
             FROM expenses
             WHERE balance_due_paise > 0",
            [],
            |r| r.get(0),
        )?;
        let customer_receivable_paise: i64 = conn.query_row(
            "SELECT COALESCE(SUM(balance_due_paise), 0)
             FROM sales
             WHERE status = 'completed' AND balance_due_paise > 0",
            [],
            |r| r.get(0),
        )?;
        let net_cash_flow_paise = gross_sales_paise - total_expenses_paise;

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
            refund_total_paise,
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
        Path::new(&self.db_path)
            .parent()
            .map(|p| p.join("backups"))
            .unwrap_or_else(|| PathBuf::from("backups"))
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
        }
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
        let Ok(_) = std::fs::create_dir_all(target_dir) else {
            return;
        };
        let mut stmt = match conn.prepare(
            "SELECT id, created_at, username, role, action, entity_type, entity_id, details
             FROM activity_logs ORDER BY id DESC LIMIT 10000",
        ) {
            Ok(s) => s,
            Err(_) => return,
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
            Err(_) => return,
        };
        let mut wtr = csv::Writer::from_writer(Vec::new());
        if wtr
            .write_record([
                "id",
                "timestamp",
                "username",
                "role",
                "action",
                "entity_type",
                "entity_id",
                "details",
            ])
            .is_err()
        {
            return;
        }
        for row in rows {
            let _ = wtr.write_record(row);
        }
        if let Ok(bytes) = wtr.into_inner() {
            let today = Self::today_str();
            let _ = crypto::atomic_write(&target_dir.join("user_activity_logs.csv"), &bytes);
            let _ = crypto::atomic_write(
                &target_dir.join(format!("tilvo_activity_{}.csv", today)),
                &bytes,
            );
        }
        // Copy tilvosmartbills.log into the backup folder alongside user activity logs
        if self.db_path != ":memory:" {
            if let Some(parent) = Path::new(&self.db_path).parent() {
                let src_log = parent.join("tilvosmartbills.log");
                if src_log.is_file() {
                    let _ = std::fs::copy(&src_log, target_dir.join("tilvosmartbills.log"));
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
        std::fs::create_dir_all(target_dir)?;
        let Some(ref key) = self.enc_key else {
            return Err(PosError::Validation("No encryption key active".into()));
        };
        let data = conn.serialize(DatabaseName::Main)?;
        let encrypted = crypto::encrypt_bytes(key, &data)?;
        let out_path = target_dir.join(filename);
        crypto::atomic_write(&out_path, &encrypted)?;
        // Task 11: keep user activity logs & app logs synced in the DB backup folder
        self.export_activity_logs_to_dir(conn, target_dir);
        Ok(out_path)
    }

    fn prune_daily_backups(dir: &Path, retention_days: i64) {
        let keep_days = retention_days.max(1);
        let today = Local::now().date_naive();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let date_opt = name
                .strip_prefix("tilvo_backup_daily_")
                .and_then(|s| s.strip_suffix(".db.enc"))
                .or_else(|| {
                    name.strip_prefix("tilvo_activity_")
                        .and_then(|s| s.strip_suffix(".csv"))
                });
            let Some(date_str) = date_opt else {
                continue;
            };
            if let Ok(file_date) = chrono::NaiveDate::parse_from_str(date_str, "%Y-%m-%d") {
                let age_days = (today - file_date).num_days();
                if age_days > keep_days {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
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
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let retention = req.retention_days.clamp(1, 365);
        let dir = req.backup_dir.trim();
        if !dir.is_empty() && self.db_path != ":memory:" {
            let candidate = Path::new(dir);
            if let Some(live_dir) = Path::new(&self.db_path).parent() {
                if candidate == live_dir {
                    return Err(PosError::Validation(
                        "Backup folder cannot be the same directory as the live database".into(),
                    ));
                }
            }
            std::fs::create_dir_all(candidate)?;
            // Verify folder is writable
            let probe = candidate.join(format!(".write_test_{}", random_hex(4)));
            std::fs::write(&probe, b"ok").map_err(|e| {
                PosError::Validation(format!("Backup folder is not writable: {}", e))
            })?;
            let _ = std::fs::remove_file(&probe);
        }
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_auto_enabled', ?)",
            [if req.auto_enabled { "true" } else { "false" }],
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_dir', ?)",
            [dir],
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_retention_days', ?)",
            [retention.to_string()],
        )?;
        self.persist(&conn)?;
        Ok(self.read_backup_config(&conn))
    }

    /// Creates today's scheduled encrypted daily backup if enabled and not yet created today.
    pub fn run_scheduled_backup_if_due(&self) -> PosResult<Option<String>> {
        if self.db_path == ":memory:" {
            return Ok(None);
        }
        let conn = self.lock();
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
        if out_path.is_file() {
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_last_date', ?)",
                [&today],
            )?;
            let status = format!("Daily backup present ({})", filename);
            conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_last_status', ?)",
                [&status],
            )?;
            self.persist(&conn)?;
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
                self.persist(&conn)?;
                Self::prune_daily_backups(&target_dir, cfg.retention_days);
                Ok(Some(created.to_string_lossy().to_string()))
            }
            Err(e) => {
                let status = format!("Failed at {}: {}", Self::now_str(), e);
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO settings (key, value) VALUES ('backup_last_status', ?)",
                    [&status],
                );
                let _ = self.persist(&conn);
                Err(e)
            }
        }
    }

    pub fn backup_database(&self, token: &str, dest_dir: &str) -> PosResult<String> {
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let stamp = Local::now().format("%Y%m%d_%H%M%S_%3f").to_string();
        let target_dir = self.effective_backup_dir(dest_dir, &conn);
        let filename = format!("tilvo_backup_manual_{}.db.enc", stamp);
        let out_path = self.write_encrypted_backup_file(&conn, &target_dir, &filename)?;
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
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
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
        Ok(())
    }

    /// Password-protected restore strictly restricted to Super Admin.
    /// Decrypts, integrity-checks, and verifies schema/edition BEFORE touching the live DB,
    /// preserves active backup/update settings, clears old sessions, and keeps a pre-restore safety backup.
    pub fn restore_database(&self, token: &str, filename: &str, password: &str) -> PosResult<String> {
        let mut conn = self.lock();
        let su = Self::require_super_admin(&conn, token)?;
        if password.is_empty() {
            return Err(PosError::Forbidden(
                "Super Admin password is required to restore a database backup".into(),
            ));
        }
        let pw_hash: String = conn.query_row(
            "SELECT password_hash FROM users WHERE id = ?1",
            params![su.id],
            |r| r.get(0),
        )?;
        if !verify_password(password, &pw_hash) {
            return Err(PosError::Forbidden("Incorrect Super Admin password".into()));
        }
        if self.db_path == ":memory:" {
            return Err(PosError::Validation(
                "Cannot restore an in-memory database".into(),
            ));
        }
        let safe_name = Self::validate_backup_filename(filename)?;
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
        let Some(ref key) = self.enc_key else {
            return Err(PosError::Validation("No encryption key active".into()));
        };

        // Decrypt and verify SQLite integrity before modifying the live DB
        let blob = std::fs::read(&backup_path)?;
        let plain = crypto::decrypt_bytes(key, &blob)?;
        let restored_conn = Self::load_bytes_into_memory_conn(&plain)?;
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

        // Snapshot active backup & update settings so restore does not silently alter schedules
        let preserved_keys = [
            "backup_auto_enabled",
            "backup_dir",
            "backup_retention_days",
            "update_auto_check",
            "update_skipped_version",
            "update_repo",
            "update_github_token",
            "issue_github_token",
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
        if let Err(e) = init_schema_and_seed_with_mode(&restored_conn, self.demo_mode) {
            let _ = std::fs::remove_file(&pre_path);
            return Err(e);
        }
        for (k, v) in preserved {
            let _ = restored_conn.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![k, v],
            );
        }

        // Invalidate ALL pre-backup sessions so revoked/disabled tokens cannot resurrect
        let _ = restored_conn.execute("DELETE FROM sessions", []);

        // Swap in-memory connection and persist atomically
        *conn = restored_conn;
        // Re-bind the caller's session strictly by matching superadmin username in the restored DB
        let restored_su_id: Option<i64> = conn
            .query_row(
                "SELECT id FROM users WHERE username = ?1 AND role = 'superadmin' AND active = 1",
                params![su.username],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(uid) = restored_su_id {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO sessions (token, user_id, created_at) VALUES (?1, ?2, ?3)",
                params![token.trim(), uid, Self::now_str()],
            );
        }
        self.persist(&conn)?;
        Ok(pre_path.to_string_lossy().to_string())
    }

    // -------------------------------------------------------------------------
    // Bug Reports & Feedback (all users submit & see own; su-admin sees all)
    // -------------------------------------------------------------------------

    pub fn submit_feedback(&self, token: &str, req: SubmitFeedbackRequest) -> PosResult<FeedbackEntry> {
        let conn = self.lock();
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
        conn.execute(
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
        let id = conn.last_insert_rowid();
        self.persist(&conn)?;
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
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let status = match req.status.trim().to_ascii_lowercase().as_str() {
            "open" => "open",
            "resolved" => "resolved",
            _ => {
                return Err(PosError::Validation(
                    "Invalid feedback status (use 'open' or 'resolved')".into(),
                ));
            }
        };
        let affected = conn.execute(
            "UPDATE feedback SET status = ?1 WHERE id = ?2",
            params![status, req.id],
        )?;
        if affected == 0 {
            return Err(PosError::NotFound("Report not found".into()));
        }
        self.persist(&conn)?;
        Ok(())
    }

    pub fn delete_feedback(&self, token: &str, id: i64) -> PosResult<()> {
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let affected = conn.execute("DELETE FROM feedback WHERE id = ?1", params![id])?;
        if affected == 0 {
            return Err(PosError::NotFound("Report not found".into()));
        }
        self.persist(&conn)?;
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
        if let Some(f) = from_date.filter(|s| !s.trim().is_empty()) {
            sql.push_str(" AND SUBSTR(created_at, 1, 10) >= ?");
            args.push(f.trim().to_string());
        }
        if let Some(t) = to_date.filter(|s| !s.trim().is_empty()) {
            sql.push_str(" AND SUBSTR(created_at, 1, 10) <= ?");
            args.push(t.trim().to_string());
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
        let conn = self.lock();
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
        conn.execute(
            "INSERT INTO error_reports (title, exception_msg, stack_or_context, source, system_info, log_excerpt, status, attempts, last_error, issue_url, created_by, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', 0, '', '', ?7, ?8)",
            params![title, exception_msg, stack_or_context, source, system_info, log_excerpt, created_by, now],
        )?;
        let id = conn.last_insert_rowid();
        self.persist(&conn)?;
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
        issue_url: &str,
        increment_attempt: bool,
    ) -> PosResult<ErrorReportEntry> {
        let conn = self.lock();
        let now = Self::now_str();
        let sent_at: Option<&str> = if status == "sent" { Some(&now) } else { None };
        let inc = if increment_attempt { 1 } else { 0 };
        let err_trim: String = last_error.chars().take(600).collect();
        conn.execute(
            "UPDATE error_reports
             SET status = ?1,
                 attempts = attempts + ?2,
                 last_error = ?3,
                 issue_url = CASE WHEN ?4 != '' THEN ?4 ELSE issue_url END,
                 sent_at = COALESCE(?5, sent_at)
             WHERE id = ?6",
            params![status, inc, err_trim, issue_url, sent_at, id],
        )?;
        self.persist(&conn)?;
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
        let conn = self.lock();
        let _su = Self::require_super_admin(&conn, token)?;
        let affected = conn.execute("DELETE FROM error_reports WHERE id = ?1", params![id])?;
        if affected == 0 {
            return Err(PosError::NotFound("Error report not found".into()));
        }
        self.persist(&conn)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 200_000,
                    notes: "Test bill".into(),
                    held_bill_id: Some(held.id),
                        invoice_date: None,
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
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 500_000,
                    notes: String::new(),
                    held_bill_id: None,
                    invoice_date: None,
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

    #[test]
    fn encrypted_db_persistence_tamper_and_backup() {
        let dir = std::env::temp_dir().join(format!("tilvosmartbills_enc_test_{}", random_hex(6)));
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
                        payment_method: "cash".into(),
                        cash_paise: 0,
                        upi_paise: 0,
                        card_paise: 0,
                        tendered_paise: 500_000,
                        notes: "Encrypted sale".into(),
                        held_bill_id: None,
                    invoice_date: None,
                    },
                )
                .unwrap();

            // Verify on-disk file is encrypted (starts with BPOSENC1, NOT SQLite format 3)
            let raw = std::fs::read(&db_file).unwrap();
            assert_eq!(&raw[..8], crypto::ENC_MAGIC);
            assert!(!raw.starts_with(b"SQLite format 3"));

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
                    payment_method: "upi".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 0,
                    notes: "Original sale".into(),
                    held_bill_id: None,
                    invoice_date: None,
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
        let saved = svc.update_settings(&admin.token, settings).unwrap();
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
                    payment_method: "cash".into(),
                    cash_paise: 0,
                    upi_paise: 0,
                    card_paise: 0,
                    tendered_paise: 500_000,
                    notes: String::new(),
                    held_bill_id: None,
                    invoice_date: None,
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
