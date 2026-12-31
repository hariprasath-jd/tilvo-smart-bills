#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod os_integration;
mod updater;

use pos_core::{
    CheckoutRequest, CloseDayRequest, CloseShiftRequest, CreateErrorReportRequest,
    CreateRefundRequestPayload, CreateStockPurchaseRequest, CreateUserRequest, ErrorReportEntry,
    HoldBillRequest, InitialSetupRequest, LinkSupplierProductRequest, OpenShiftRequest,
    PartialReturnRequest, PosError,
    PosService, QuoteRequest, RecordExpensePaymentRequest, RecordSalePaymentRequest,
    RecordStockPurchasePaymentRequest, RepurchaseSaleRequest, RestoreBackupRequest,
    ReviewRefundRequestPayload, SaveBackupConfigRequest, SaveUpdateConfigRequest,
    SetFontSizeRequest, ShiftCashMovementRequest, StockAdjustmentRequest, StoreSettings,
    SubmitFeedbackRequest, UpdateFeedbackStatusRequest, UpdateSaleRequest, UpdateUserRequest,
    UpsertCategoryRequest, UpsertCustomerRequest, UpsertExpenseRequest, UpsertProductRequest,
    UpsertSupplierRequest, VoidSaleRequest,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

static LOG_MUTEX: Mutex<()> = Mutex::new(());
static ACTIVE_REQUESTS: AtomicUsize = AtomicUsize::new(0);
static UNAUTH_ERR_RATE: Mutex<Vec<std::time::Instant>> = Mutex::new(Vec::new());
const MAX_CONCURRENT_REQUESTS: usize = 64;

#[cfg(target_os = "windows")]
fn message_box(text: &str, kind: u32) -> i32 {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: *mut std::ffi::c_void, text: *const u16, caption: *const u16, kind: u32) -> i32;
    }
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (text, caption) = (wide(text), wide("Tilvo Smart Bills"));
    // SAFETY: both strings are NUL-terminated and outlive the call; a null owner is allowed.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), caption.as_ptr(), kind) }
}

/// Asks before going back to an earlier copy, because bills made after it would be lost.
fn confirm_recovery(question: &str) -> bool {
    eprintln!("{}", question);
    #[cfg(target_os = "windows")]
    {
        const MB_YESNO: u32 = 0x4;
        const MB_ICONWARNING: u32 = 0x30;
        const MB_DEFBUTTON2: u32 = 0x100;
        const IDYES: i32 = 6;
        message_box(question, MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES
    }
    #[cfg(not(target_os = "windows"))]
    {
        eprintln!("Start again with --recover to use this copy.");
        false
    }
}

/// Opens the data file, or explains in plain words why it cannot be opened and exits.
fn open_database(db_path: &str, no_open: bool, recover: bool) -> Arc<PosService> {
    let err = match PosService::open(db_path) {
        Ok(s) => {
            if let Some(copy) = s.upgraded_from_copy() {
                log_event(
                    db_path,
                    "INFO",
                    "SYSTEM",
                    &format!("Data moved to v{}. All records checked. Old file kept as {}", updater::APP_VERSION, copy.display()),
                );
            }
            return Arc::new(s);
        }
        Err(e) => e,
    };
    log_event(db_path, "ERROR", "SYSTEM", &format!("Failed to open data file {}: {}", db_path, err));
    match err {
        PosError::Conflict(_) => {
            // Another copy holds the data file. It may only have been slow to answer the first time.
            if try_reopen_existing(db_path, no_open) {
                std::process::exit(0);
            }
            fatal_startup(
                "Tilvo Smart Bills is already running but is not answering. Restart the computer and open the app again.",
                &err.to_string(),
            )
        }
        PosError::DataFileDamaged(_) => {
            let Some(copy) = PosService::find_recovery_copy(db_path) else {
                fatal_startup(
                    "The data file is damaged or missing, and no readable backup was found on this computer. Do not delete anything. Contact support, and keep any backup drive ready.",
                    &err.to_string(),
                );
            };
            let last_bill = if copy.last_bill_at.is_empty() {
                "It has no bills in it.".to_string()
            } else {
                format!("Its last bill is from {}. Bills made after that will be missing.", copy.last_bill_at)
            };
            let question = format!(
                "The data file is damaged or missing.\n\n{}:\n{}\n{}\n\nUse this copy? The damaged file will be kept.",
                if copy.from_live_file { "Most of it can still be read" } else { "A good earlier copy was found" },
                copy.path.display(),
                last_bill
            );
            if !recover && !confirm_recovery(&question) {
                std::process::exit(1);
            }
            match PosService::recover_from_copy(db_path, &copy)
                .and_then(|kept| PosService::open(db_path).map(|svc| (svc, kept)))
            {
                Ok((svc, kept)) => {
                    log_event(
                        db_path,
                        "WARN",
                        "DB",
                        &format!("Recovered from {} (damaged file kept: {:?})", copy.path.display(), kept),
                    );
                    Arc::new(svc)
                }
                Err(e) => fatal_startup(
                    "The earlier copy could not be put back. Nothing was deleted. Check that the disk is not full, then try again.",
                    &e.to_string(),
                ),
            }
        }
        _ => fatal_startup(
            "Tilvo Smart Bills could not open its data file. Do not delete anything. Close other copies of the app, check that the disk is not full, then try again.",
            &err.to_string(),
        ),
    }
}

const LISTENER_CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

/// False only when connections are refused, meaning that nothing listens on the port any more.
fn is_listening(port: u16) -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    match std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(3)) {
        Err(e) => e.kind() != std::io::ErrorKind::ConnectionRefused,
        Ok(_) => true,
    }
}

/// Listens again on the same port, so open windows keep working.
fn rebind(addr: &str) -> std::io::Result<Server> {
    let mut last = None;
    for _ in 0..240 {
        match Server::http(addr) {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::Other,
        last.map_or_else(String::new, |e| e.to_string()),
    ))
}

/// The release build has no console on Windows, so without this a failed start shows nothing.
fn fatal_startup(message: &str, detail: &str) -> ! {
    eprintln!("{} ({})", message, detail);
    #[cfg(target_os = "windows")]
    message_box(&format!("{}\n\nDetails: {}", message, detail), 0x10); // MB_ICONERROR
    std::process::exit(1)
}

struct RequestGuard;
impl Drop for RequestGuard {
    fn drop(&mut self) {
        ACTIVE_REQUESTS.fetch_sub(1, Ordering::AcqRel);
    }
}

struct AppCtx {
    svc: Arc<PosService>,
    update_state: updater::SharedUpdateState,
    boot_id: String,
    installing: AtomicBool,
    folder_picker_open: AtomicBool,
}

#[derive(Deserialize)]
struct SettingsReq {
    #[serde(flatten)]
    settings: StoreSettings,
    #[serde(default)]
    confirm_password: Option<String>,
}

#[derive(Deserialize)]
struct LoginReq {
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct IdReq {
    id: i64,
}

#[derive(Deserialize)]
struct RefundReq {
    id: i64,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    password: Option<String>,
    #[serde(default)]
    refund_method: Option<String>,
}

#[derive(Deserialize)]
struct CsvImportReq {
    csv_text: String,
}

#[derive(Deserialize)]
struct BackupReq {
    #[serde(default)]
    dest_dir: String,
}

#[derive(Deserialize)]
struct BackupFileReq {
    filename: String,
}

#[derive(Deserialize)]
struct SkipVersionReq {
    #[serde(default)]
    version: String,
}

#[derive(Deserialize)]
struct OpenReleaseReq {
    #[serde(default)]
    url: String,
}

#[derive(Deserialize)]
struct IssueTokenReq {
    #[serde(default)]
    token: String,
    #[serde(default)]
    clear: bool,
}

fn scrub_sensitive_text(raw: &str) -> String {
    let mut s = raw.to_string();
    for var in ["USERPROFILE", "HOME", "LOCALAPPDATA", "APPDATA", "USERNAME", "USER"] {
        if let Ok(val) = env::var(var) {
            let trimmed = val.trim();
            if trimmed.len() >= 3 && !trimmed.eq_ignore_ascii_case("root") {
                s = s.replace(trimmed, &format!("<{}>", var));
            }
        }
    }
    s
}

fn allow_unauth_error_report() -> bool {
    let mut stamps = UNAUTH_ERR_RATE.lock().unwrap_or_else(|e| e.into_inner());
    let cutoff = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(3600))
        .unwrap_or_else(std::time::Instant::now);
    stamps.retain(|t| *t >= cutoff);
    if stamps.len() >= 5 {
        return false;
    }
    stamps.push(std::time::Instant::now());
    true
}

fn read_recent_log_tail(db_path: &str, max_lines: usize) -> String {
    let log_path = Path::new(db_path)
        .parent()
        .map(|p| p.join("tilvosmartbills.log"))
        .unwrap_or_else(|| PathBuf::from("tilvosmartbills.log"));
    let raw = fs::read_to_string(&log_path).unwrap_or_default();
    let lines: Vec<&str> = raw.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    scrub_sensitive_text(&lines[start..].join("\n"))
}

fn collect_system_info() -> String {
    format!(
        "App: Tilvo Smart Bills v{}\nEdition: {}\nArch: {}\nOS: {} ({})\n",
        updater::APP_VERSION,
        updater::app_edition(),
        updater::app_arch(),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

/// Reports can end up on a public GitHub page. A failed sign-in even logs whatever was typed as the
/// username, sometimes a password, so the rest of such a line is dropped rather than parsed.
fn hide_usernames(log: &str) -> String {
    const MARKERS: [&str; 4] = ["(user=", "(owner=", " submitted by ", " cleared by "];
    log.lines()
        .map(|line| match MARKERS.iter().filter_map(|m| line.find(m).map(|i| i + m.len())).min() {
            Some(end) => format!("{}<hidden>", &line[..end]),
            None => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_error_issue_body(report: &ErrorReportEntry) -> String {
    let mut body = String::new();
    body.push_str("### Unhandled Exception Report\n\n");
    body.push_str(&format!("- **Source:** `{}`\n", report.source));
    body.push_str(&format!("- **Reported At:** {}\n\n", report.created_at));
    body.push_str("#### Exception Message\n```\n");
    body.push_str(&scrub_sensitive_text(&report.exception_msg));
    body.push_str("\n```\n\n");
    if !report.stack_or_context.trim().is_empty() {
        body.push_str("#### Stack / Context\n```\n");
        body.push_str(&scrub_sensitive_text(&report.stack_or_context));
        body.push_str("\n```\n\n");
    }
    body.push_str("#### System Information\n```\n");
    body.push_str(&scrub_sensitive_text(&report.system_info));
    body.push_str("\n```\n\n");
    if !report.log_excerpt.trim().is_empty() {
        body.push_str("#### Recent Logs (Last 80 lines, scrubbed)\n```\n");
        body.push_str(&scrub_sensitive_text(&hide_usernames(&report.log_excerpt)));
        body.push_str("\n```\n");
    }
    body
}

fn is_permanent_http_4xx(err_msg: &str) -> bool {
    err_msg.contains("HTTP 401")
        || err_msg.contains("HTTP 403")
        || err_msg.contains("HTTP 404")
        || err_msg.contains("HTTP 422")
}

fn try_deliver_error_report(svc: &PosService, report: &ErrorReportEntry) -> ErrorReportEntry {
    let (repo, token) = svc.load_issue_token_internal();
    let body = format_error_issue_body(report);
    match updater::submit_github_issue(&repo, &token, &report.title, &body) {
        updater::IssueSubmitOutcome::Sent(issue_url) => {
            log_event(
                svc.db_path(),
                "INFO",
                "ERROR_REPORT",
                &format!("Submitted GitHub issue for report #{}: {}", report.id, issue_url),
            );
            svc.update_error_report_delivery(report.id, "sent", "", &issue_url, true)
                .unwrap_or_else(|_| report.clone())
        }
        updater::IssueSubmitOutcome::NeedsManualBrowser(manual_url) => {
            log_event(
                svc.db_path(),
                "INFO",
                "ERROR_REPORT",
                &format!("Stored report #{} locally (no API token configured; pre-filled GitHub URL ready)", report.id),
            );
            svc.update_error_report_delivery(
                report.id,
                "manual",
                "Online, no GitHub API token configured - click Open GitHub Issue to submit directly.",
                &manual_url,
                true,
            )
            .unwrap_or_else(|_| report.clone())
        }
        updater::IssueSubmitOutcome::Offline(msg) => {
            log_event(
                svc.db_path(),
                "WARN",
                "ERROR_REPORT",
                &format!("Report #{} queued for retry (offline): {}", report.id, msg),
            );
            svc.update_error_report_delivery(report.id, "pending", &msg, "", true)
                .unwrap_or_else(|_| report.clone())
        }
        updater::IssueSubmitOutcome::Failed(msg) => {
            let next_status = if is_permanent_http_4xx(&msg) { "failed" } else { "pending" };
            log_event(
                svc.db_path(),
                "ERROR",
                "ERROR_REPORT",
                &format!("Report #{} submission failed ({}): {}", report.id, next_status, msg),
            );
            svc.update_error_report_delivery(report.id, next_status, &msg, "", true)
                .unwrap_or_else(|_| report.clone())
        }
    }
}

const HTML_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'";

fn json_response(status: u16, body: Value) -> Response<std::io::Cursor<Vec<u8>>> {
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{}".to_vec());
    let header = Header::from_bytes(&b"Content-Type"[..], &b"application/json; charset=utf-8"[..])
        .unwrap();
    let cache = Header::from_bytes(&b"Cache-Control"[..], &b"no-store"[..]).unwrap();
    let xfo = Header::from_bytes(&b"X-Frame-Options"[..], &b"DENY"[..]).unwrap();
    let xcto = Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..]).unwrap();
    Response::from_data(bytes)
        .with_status_code(StatusCode(status))
        .with_header(header)
        .with_header(cache)
        .with_header(xfo)
        .with_header(xcto)
}

fn error_response(db_path: &str, err: PosError) -> Response<std::io::Cursor<Vec<u8>>> {
    let (status, msg) = match &err {
        PosError::Unauthorized => (401, err.to_string()),
        PosError::Forbidden(_) => (403, err.to_string()),
        PosError::NotFound(_) => (404, err.to_string()),
        PosError::Conflict(_) => (409, err.to_string()),
        PosError::Validation(_) | PosError::Csv(_) | PosError::Json(_) => (400, err.to_string()),
        PosError::Database(_) => {
            log_event(db_path, "ERROR", "DB", &format!("Internal database error: {}", err));
            (500, "The database could not complete this. Please try again. If it keeps happening, restart Tilvo Smart Bills.".to_string())
        }
        PosError::DataFileDamaged(_) => {
            log_event(db_path, "ERROR", "DB", &err.to_string());
            (500, "The data file is damaged. Close the app and open it again to recover it.".to_string())
        }
        PosError::Io(_) => {
            log_event(db_path, "ERROR", "IO", &format!("File I/O error: {}", err));
            (500, "The data file could not be read or written. Check that the disk is not full, then try again.".to_string())
        }
    };
    json_response(status, json!({ "error": msg }))
}

fn ct_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn extract_cookie(req: &Request, name: &str) -> String {
    for h in req.headers() {
        if h.field.equiv("Cookie") {
            for part in h.value.as_str().split(';') {
                let mut kv = part.trim().splitn(2, '=');
                if let (Some(k), Some(v)) = (kv.next(), kv.next()) {
                    if k.trim() == name {
                        return v.trim().to_string();
                    }
                }
            }
        }
    }
    String::new()
}

fn is_allowed_origin(req: &Request, port: u16) -> bool {
    let allowed1 = format!("http://127.0.0.1:{}", port);
    let allowed2 = format!("http://localhost:{}", port);
    let host1 = format!("127.0.0.1:{}", port);
    let host2 = format!("localhost:{}", port);
    for h in req.headers() {
        if h.field.equiv("Host") {
            let v = h.value.as_str().trim().to_ascii_lowercase();
            if !v.is_empty() && v != host1 && v != host2 {
                return false;
            }
        }
        if h.field.equiv("Sec-Fetch-Site") {
            let v = h.value.as_str().trim().to_ascii_lowercase();
            if v == "cross-site" {
                return false;
            }
        }
        if h.field.equiv("Origin") {
            let v = h.value.as_str().trim();
            if !v.is_empty() && (v == "null" || (v != allowed1 && v != allowed2)) {
                return false;
            }
        }
    }
    true
}

fn forbidden_page() -> Response<std::io::Cursor<Vec<u8>>> {
    let html = b"<!DOCTYPE html><html><head><meta charset='utf-8'><title>Access Restricted</title></head><body style='font-family:Segoe UI,Arial,sans-serif;padding:40px;background:#f3f5f7;color:#131820;text-align:center;'><h2>Access Restricted</h2><p>Tilvo Smart Bills can only be opened from inside the Tilvo Smart Bills desktop application.</p></body></html>".to_vec();
    let ct = Header::from_bytes(&b"Content-Type"[..], &b"text/html; charset=utf-8"[..]).unwrap();
    let xcto = Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..]).unwrap();
    let xfo = Header::from_bytes(&b"X-Frame-Options"[..], &b"DENY"[..]).unwrap();
    let csp = Header::from_bytes(&b"Content-Security-Policy"[..], HTML_CSP.as_bytes()).unwrap();
    Response::from_data(html)
        .with_status_code(StatusCode(403))
        .with_header(ct)
        .with_header(xcto)
        .with_header(xfo)
        .with_header(csp)
}

const MAX_JSON_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BACKUP_BYTES: u64 = 1024 * 1024 * 1024;

fn read_body(req: &mut Request, limit: u64) -> Result<Vec<u8>, PosError> {
    use std::io::Read;
    let mut buf = Vec::new();
    req.as_reader().take(limit + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > limit {
        return Err(PosError::Validation(format!("Request body exceeds {} MB limit", limit / 1024 / 1024)));
    }
    Ok(buf)
}

fn read_json<T: for<'de> Deserialize<'de>>(req: &mut Request) -> Result<T, PosError> {
    Ok(serde_json::from_slice(&read_body(req, MAX_JSON_BYTES)?)?)
}

#[derive(Deserialize)]
struct ChangePasswordReq {
    current_password: String,
    new_password: String,
}

#[derive(Deserialize)]
struct BackupPasswordReq {
    /// The Super Admin's own password.
    password: String,
    backup_password: String,
}

fn extract_token(req: &Request) -> String {
    for h in req.headers() {
        if h.field.equiv("X-Auth-Token") {
            return h.value.as_str().trim().to_string();
        }
        if h.field.equiv("Authorization") {
            let v = h.value.as_str().trim();
            if let Some(tok) = v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")) {
                return tok.trim().to_string();
            }
        }
    }
    String::new()
}

fn parse_query(url: &str) -> (&str, HashMap<String, String>) {
    let mut parts = url.splitn(2, '?');
    let path = parts.next().unwrap_or("/");
    let mut map = HashMap::new();
    if let Some(qs) = parts.next() {
        for pair in qs.split('&') {
            if pair.is_empty() {
                continue;
            }
            let mut kv = pair.splitn(2, '=');
            let k = percent_decode(kv.next().unwrap_or(""));
            let v = percent_decode(kv.next().unwrap_or(""));
            map.insert(k, v);
        }
    }
    (path, map)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                    out.push((h << 4) | l);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "jpg" | "jpeg" => "image/jpeg",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

fn embedded_asset(rel: &str) -> Option<(&'static [u8], &'static str)> {
    match rel {
        "index.html" => Some((include_bytes!("../../../frontend/index.html"), "text/html; charset=utf-8")),
        "styles.css" => Some((include_bytes!("../../../frontend/styles.css"), "text/css; charset=utf-8")),
        "api.js" => Some((include_bytes!("../../../frontend/api.js"), "application/javascript; charset=utf-8")),
        "print.js" => Some((include_bytes!("../../../frontend/print.js"), "application/javascript; charset=utf-8")),
        "ui.js" => Some((include_bytes!("../../../frontend/ui.js"), "application/javascript; charset=utf-8")),
        "app.js" => Some((include_bytes!("../../../frontend/app.js"), "application/javascript; charset=utf-8")),
        _ => None,
    }
}

fn resolve_frontend_dir() -> Option<PathBuf> {
    if let Ok(p) = env::var("POS_FRONTEND_DIR") {
        let pb = PathBuf::from(p);
        if pb.join("index.html").is_file() {
            return Some(pb);
        }
    }
    if let Some(exe_fe) = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("frontend")))
    {
        if exe_fe.join("index.html").is_file() {
            return Some(exe_fe);
        }
    }
    None
}

fn perform_update_check(ctx: &AppCtx) {
    let db_log = ctx.svc.db_path();
    {
        let mut st = ctx.update_state.lock().unwrap_or_else(|e| e.into_inner());
        if st.checking {
            return;
        }
        st.checking = true;
        st.error = None;
    }
    let (cfg, raw_token) = ctx.svc.load_update_config_internal();
    log_event(
        db_log,
        "INFO",
        "UPDATE",
        &format!(
            "Checking for updates (current=v{}, edition={}, arch={})",
            updater::APP_VERSION,
            updater::app_edition(),
            updater::app_arch()
        ),
    );
    let res = updater::check_latest_release(&cfg.repo, &raw_token);
    let ts = updater::now_iso_utc();
    ctx.svc.record_update_checked(&ts);
    if let Ok(mut st) = ctx.update_state.lock() {
        st.checking = false;
        st.last_checked = ts;
        match res {
            Ok(info) => {
                let newer = updater::is_newer_version(updater::APP_VERSION, &info.version);
                let asset_desc = info
                    .asset
                    .as_ref()
                    .map(|a| format!("{} ({} bytes)", a.name, a.size))
                    .unwrap_or_else(|| "none matched".to_string());
                if newer {
                    log_event(
                        db_log,
                        "INFO",
                        "UPDATE",
                        &format!(
                            "Update available: v{} -> v{} (asset={})",
                            updater::APP_VERSION,
                            info.version,
                            asset_desc
                        ),
                    );
                } else {
                    log_event(
                        db_log,
                        "INFO",
                        "UPDATE",
                        &format!(
                            "Already up to date (current=v{}, latest=v{})",
                            updater::APP_VERSION,
                            info.version
                        ),
                    );
                }
                st.release = Some(info);
                st.error = None;
            }
            Err(err) => {
                log_event(db_log, "WARN", "UPDATE", &format!("Update check failed: {}", err));
                st.error = Some(err);
            }
        }
    }
}

fn build_update_status(ctx: &AppCtx, is_admin: bool) -> Value {
    let (cfg, _) = ctx.svc.load_update_config_internal();
    let st = ctx
        .update_state
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let current = updater::APP_VERSION;
    let update_available = st
        .release
        .as_ref()
        .map(|r| updater::is_newer_version(current, &r.version))
        .unwrap_or(false);
    let is_skipped = update_available
        && st
            .release
            .as_ref()
            .map(|r| !cfg.skipped_version.is_empty() && cfg.skipped_version == r.version)
            .unwrap_or(false);
    let last_checked = if !st.last_checked.is_empty() {
        st.last_checked
    } else {
        cfg.last_checked
    };

    let release_json = st.release.as_ref().map(|r| {
        if is_admin {
            let asset_json = r.asset.as_ref().map(|a| {
                json!({
                    "name": a.name,
                    "size": a.size,
                    "is_exe": a.is_exe,
                })
            });
            json!({
                "tag_name": r.tag_name,
                "version": r.version,
                "name": r.name,
                "body": r.body,
                "published_at": r.published_at,
                "asset": asset_json,
            })
        } else {
            json!({
                "tag_name": r.tag_name,
                "version": r.version,
                "name": r.name,
                "published_at": r.published_at,
            })
        }
    });

    let mut out = json!({
        "current_version": current,
        "edition": updater::app_edition(),
        "arch": updater::app_arch(),
        "boot_id": ctx.boot_id,
        "checking": st.checking,
        "update_available": update_available,
        "is_skipped": is_skipped,
        "release": release_json,
        "last_checked": last_checked,
        "error": if is_admin { st.error } else { None },
    });
    if is_admin {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("auto_check".to_string(), json!(cfg.auto_check));
            obj.insert("skipped_version".to_string(), json!(cfg.skipped_version));
        }
    }
    out
}

/// Runs `f` and turns a panic into `None`, so one fault cannot take down a request without a
/// reply or silently end a background job. The panic hook has already written crash.log.
fn guarded<T>(db_path: &str, what: &str, f: impl FnOnce() -> T) -> Option<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => Some(v),
        Err(_) => {
            log_event(db_path, "ERROR", "PANIC", &format!("Recovered from a crash in {}", what));
            None
        }
    }
}

fn handle_api(ctx: &AppCtx, mut req: Request, path: &str, query: HashMap<String, String>) {
    let svc = &ctx.svc;
    let method = req.method().clone();
    let token = extract_token(&req);

    if method == Method::Options {
        let _ = req.respond(json_response(403, json!({ "error": "Cross-origin access is disabled" })));
        return;
    }

    let result: Option<Result<Value, PosError>> = guarded(svc.db_path(), path, || match (method, path) {
        (Method::Get, "/api/health") => Ok(json!({
            "ok": true,
            "mode": "server",
            "demo_mode": svc.is_demo(),
            "app_version": updater::APP_VERSION,
            "app_edition": updater::app_edition(),
            "app_arch": updater::app_arch(),
            "boot_id": ctx.boot_id,
        })),
        (Method::Get, "/api/setup-status") => svc.needs_setup().map(|needs_setup| {
            json!({
                "needs_setup": needs_setup,
                "demo_mode": svc.is_demo(),
                "app_version": updater::APP_VERSION,
                "app_edition": updater::app_edition(),
                "app_arch": updater::app_arch(),
                "boot_id": ctx.boot_id,
            })
        }),
        (Method::Post, "/api/setup") => read_json::<InitialSetupRequest>(&mut req)
            .and_then(|b| svc.setup_store(b))
            .and_then(|r| {
                log_event(
                    svc.db_path(),
                    "INFO",
                    "AUTH",
                    &format!("Initial store setup completed (owner={})", r.user.username),
                );
                let mut v = serde_json::to_value(r)?;
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("demo_mode".to_string(), json!(svc.is_demo()));
                    obj.insert("app_version".to_string(), json!(updater::APP_VERSION));
                    obj.insert("app_edition".to_string(), json!(updater::app_edition()));
                    obj.insert("app_arch".to_string(), json!(updater::app_arch()));
                    obj.insert("boot_id".to_string(), json!(ctx.boot_id));
                }
                Ok(v)
            }),
        // Body: the backup password, a line break, then the backup file as it is.
        (Method::Post, "/api/setup/restore") => svc
            .needs_setup()
            .and_then(|open| {
                if open {
                    read_body(&mut req, MAX_BACKUP_BYTES)
                } else {
                    Err(PosError::Conflict("Store setup is already completed".into()))
                }
            })
            .and_then(|body| {
                let cut = body
                    .iter()
                    .position(|b| *b == b'\n')
                    .ok_or_else(|| PosError::Validation("Choose a backup file".into()))?;
                let password = String::from_utf8_lossy(&body[..cut]).to_string();
                svc.restore_at_setup(&body[cut + 1..], &password)
            })
            .map(|_| {
                log_event(svc.db_path(), "WARN", "BACKUP", "Shop restored from a backup during first setup");
                json!({ "ok": true })
            }),

        // Auth
        (Method::Post, "/api/login") => read_json::<LoginReq>(&mut req)
            .and_then(|b| {
                let attempted_user = b.username.trim().to_string();
                match svc.login(&b.username, &b.password) {
                    Ok(r) => {
                        log_event(
                            svc.db_path(),
                            "INFO",
                            "AUTH",
                            &format!(
                                "User signed in (user={}, role={})",
                                r.user.username,
                                r.user.role.as_str()
                            ),
                        );
                        Ok(r)
                    }
                    Err(e) => {
                        log_event(
                            svc.db_path(),
                            "WARN",
                            "AUTH",
                            &format!("Failed sign-in attempt (user={}): {}", attempted_user, e),
                        );
                        Err(e)
                    }
                }
            })
            .and_then(|r| {
                let is_su = r.user.role.is_super_admin();
                let mut v = serde_json::to_value(r)?;
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("demo_mode".to_string(), json!(svc.is_demo()));
                    obj.insert("app_version".to_string(), json!(updater::APP_VERSION));
                    obj.insert("app_edition".to_string(), json!(updater::app_edition()));
                    obj.insert("app_arch".to_string(), json!(updater::app_arch()));
                    obj.insert("boot_id".to_string(), json!(ctx.boot_id));
                    if is_su {
                        obj.insert("db_path".to_string(), json!(svc.db_path()));
                    }
                }
                Ok(v)
            }),
        (Method::Post, "/api/logout") => {
            let who = svc
                .get_session(&token)
                .map(|(u, _)| u.username)
                .unwrap_or_else(|_| "unknown".to_string());
            svc.logout(&token).map(|_| {
                log_event(svc.db_path(), "INFO", "AUTH", &format!("User signed out (user={})", who));
                json!({ "ok": true })
            })
        }
        (Method::Get, "/api/session") => svc.get_session(&token).map(|(user, settings)| {
            let is_su = user.role.is_super_admin();
            let mut v = json!({
                "user": user,
                "settings": settings,
                "demo_mode": svc.is_demo(),
                "app_version": updater::APP_VERSION,
                "app_edition": updater::app_edition(),
                "app_arch": updater::app_arch(),
                "boot_id": ctx.boot_id,
            });
            if is_su {
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("db_path".to_string(), json!(svc.db_path()));
                }
            }
            v
        }),
        (Method::Post, "/api/profile/font-size") => read_json::<SetFontSizeRequest>(&mut req)
            .and_then(|b| svc.set_my_font_size(&token, &b.font_size))
            .and_then(|u| Ok(serde_json::to_value(u)?)),

        (Method::Post, "/api/profile/password") => read_json::<ChangePasswordReq>(&mut req)
            .and_then(|b| svc.change_my_password(&token, &b.current_password, &b.new_password))
            .map(|_| json!({ "ok": true })),

        // Users
        (Method::Get, "/api/users") => svc
            .list_users(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/users/create") => read_json::<CreateUserRequest>(&mut req)
            .and_then(|b| svc.create_user(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/users/update") => read_json::<UpdateUserRequest>(&mut req)
            .and_then(|b| svc.update_user(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/users/delete") => read_json::<IdReq>(&mut req)
            .and_then(|b| svc.delete_user(&token, b.id))
            .map(|_| json!({ "ok": true })),

        // Settings
        (Method::Get, "/api/settings") => svc
            .get_settings(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/settings") => read_json::<SettingsReq>(&mut req)
            .and_then(|b| {
                svc.update_settings_confirmed(
                    &token,
                    b.settings,
                    Some(b.confirm_password.as_deref().unwrap_or("")),
                )
            })
            .and_then(|r| Ok(serde_json::to_value(r)?)),

        // Dashboard
        (Method::Get, "/api/dashboard") => svc
            .get_dashboard_snapshot(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),

        // Products & Stock
        (Method::Get, "/api/products") => svc
            .list_products(
                &token,
                query.get("search").map(|s| s.as_str()),
                query.get("category").map(|s| s.as_str()),
                query.get("low_stock").map(|s| s == "1" || s == "true").unwrap_or(false),
                query.get("include_inactive").map(|s| s == "1" || s == "true").unwrap_or(false),
            )
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/categories") => svc
            .list_categories(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/categories/manage") => svc
            .list_category_records(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/categories/upsert") => read_json::<UpsertCategoryRequest>(&mut req)
            .and_then(|b| svc.upsert_category(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/categories/delete") => read_json::<IdReq>(&mut req)
            .and_then(|b| svc.delete_category(&token, b.id))
            .map(|_| json!({ "ok": true })),
        (Method::Post, "/api/products/upsert") => read_json::<UpsertProductRequest>(&mut req)
            .and_then(|b| svc.upsert_product(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/products/delete") => read_json::<IdReq>(&mut req)
            .and_then(|b| svc.delete_product(&token, b.id))
            .map(|_| json!({ "ok": true })),
        (Method::Post, "/api/products/adjust-stock") => read_json::<StockAdjustmentRequest>(&mut req)
            .and_then(|b| svc.adjust_stock(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/stock-movements") => svc
            .list_stock_movements(
                &token,
                query.get("limit").and_then(|s| s.parse().ok()).unwrap_or(100),
            )
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/products/export-csv") => svc
            .export_products_csv(&token)
            .map(|csv| json!({ "csv": csv })),
        (Method::Post, "/api/products/import-csv") => read_json::<CsvImportReq>(&mut req)
            .and_then(|b| svc.import_products_csv(&token, &b.csv_text))
            .and_then(|r| Ok(serde_json::to_value(r)?)),

        // Customers
        (Method::Get, "/api/customers") => svc
            .list_customers(&token, query.get("search").map(|s| s.as_str()))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/customers/detail") => {
            let id = query.get("id").and_then(|s| s.parse().ok()).unwrap_or(0);
            svc.get_customer_detail(&token, id)
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/customers/upsert") => read_json::<UpsertCustomerRequest>(&mut req)
            .and_then(|b| svc.upsert_customer(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/customers/payment") => {
            read_json::<pos_core::models::RecordCustomerPaymentRequest>(&mut req)
                .and_then(|b| svc.record_customer_payment(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/customers/payments/void") => {
            read_json::<pos_core::models::VoidPaymentRequest>(&mut req)
                .and_then(|b| svc.void_customer_payment(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/customers/delete") => read_json::<IdReq>(&mut req)
            .and_then(|b| svc.delete_customer(&token, b.id))
            .map(|_| json!({ "ok": true })),

        // Billing & Sales
        (Method::Post, "/api/quote") => read_json::<QuoteRequest>(&mut req)
            .and_then(|b| svc.quote_sale(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/checkout") => read_json::<CheckoutRequest>(&mut req)
            .and_then(|b| svc.checkout(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/sales") => svc
            .list_sales(
                &token,
                query.get("search").map(|s| s.as_str()),
                query.get("from").map(|s| s.as_str()),
                query.get("to").map(|s| s.as_str()),
                query.get("limit").and_then(|s| s.parse().ok()).unwrap_or(100),
            )
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/sales/detail") => {
            let id = query.get("id").and_then(|s| s.parse().ok()).unwrap_or(0);
            svc.get_sale(&token, id)
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/sales/update") => read_json::<UpdateSaleRequest>(&mut req)
            .and_then(|b| svc.update_sale(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/sales/refund") => read_json::<RefundReq>(&mut req)
            .and_then(|b| {
                svc.refund_sale_with_method(
                    &token,
                    b.id,
                    &b.reason,
                    b.password.as_deref(),
                    b.refund_method.as_deref(),
                )
            })
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/sales/void") => read_json::<VoidSaleRequest>(&mut req)
            .and_then(|b| svc.void_sale(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/sales/return") => read_json::<PartialReturnRequest>(&mut req)
            .and_then(|b| svc.partial_return_sale(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/sales/returns") => {
            let sid = query.get("sale_id").and_then(|s| s.parse().ok());
            svc.list_sale_returns(&token, sid)
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/refund-requests/create") => {
            read_json::<CreateRefundRequestPayload>(&mut req)
                .and_then(|b| svc.create_refund_request(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Get, "/api/refund-requests") => svc
            .list_refund_requests(&token, query.get("status").map(|s| s.as_str()))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/refund-requests/review") => {
            read_json::<ReviewRefundRequestPayload>(&mut req)
                .and_then(|b| svc.review_refund_request(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/sales/repurchase") => read_json::<RepurchaseSaleRequest>(&mut req)
            .and_then(|b| svc.repurchase_sale(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/sales/payment") => read_json::<RecordSalePaymentRequest>(&mut req)
            .and_then(|b| svc.record_sale_payment(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/sales/payments") => {
            let sale_id = query.get("sale_id").and_then(|s| s.parse().ok()).unwrap_or(0);
            svc.list_sale_payments(&token, sale_id)
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Get, "/api/sales/export-csv") => svc
            .export_sales_csv(
                &token,
                query.get("from").map(|s| s.as_str()),
                query.get("to").map(|s| s.as_str()),
            )
            .map(|csv| json!({ "csv": csv })),

        // Shifts (Cash Drawer Float, Pay-In / Drop, X-Report)
        (Method::Get, "/api/shifts/active") => svc
            .get_active_shift(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/shifts/open") => read_json::<OpenShiftRequest>(&mut req)
            .and_then(|b| svc.open_shift(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/shifts/cash-movement") => {
            read_json::<ShiftCashMovementRequest>(&mut req)
                .and_then(|b| svc.record_shift_cash_movement(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/shifts/close") => read_json::<CloseShiftRequest>(&mut req)
            .and_then(|b| svc.close_shift(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/shifts") => svc
            .list_shifts(
                &token,
                query.get("limit").and_then(|s| s.parse().ok()).unwrap_or(50),
            )
            .and_then(|r| Ok(serde_json::to_value(r)?)),

        // Day-End Close (Z-Report)
        (Method::Get, "/api/day-end/preview") => svc
            .preview_day_end(&token, query.get("date").map(|s| s.as_str()))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/day-end/close") => read_json::<CloseDayRequest>(&mut req)
            .and_then(|b| svc.close_day(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/day-end/history") => svc
            .list_day_closes(
                &token,
                query.get("limit").and_then(|s| s.parse().ok()).unwrap_or(90),
            )
            .and_then(|r| Ok(serde_json::to_value(r)?)),

        // Suppliers & Bulk Stock-In Purchase Bills (Admin Only)
        (Method::Get, "/api/suppliers") => svc
            .list_suppliers(&token, query.get("search").map(|s| s.as_str()))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/suppliers/upsert") => read_json::<UpsertSupplierRequest>(&mut req)
            .and_then(|b| svc.upsert_supplier(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/suppliers/delete") => read_json::<IdReq>(&mut req)
            .and_then(|b| svc.delete_supplier(&token, b.id))
            .map(|_| json!({"ok": true})),
        (Method::Get, "/api/suppliers/detail") => {
            let id = query.get("id").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            svc.get_supplier_detail(&token, id)
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/suppliers/payment") => {
            read_json::<pos_core::models::RecordSupplierPaymentRequest>(&mut req)
                .and_then(|b| svc.record_supplier_payment(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/suppliers/payments/void") => {
            read_json::<pos_core::models::VoidPaymentRequest>(&mut req)
                .and_then(|b| svc.void_supplier_payment(&token, b))
                .map(|_| json!({"ok": true}))
        }
        (Method::Post, "/api/suppliers/products/link") => {
            read_json::<LinkSupplierProductRequest>(&mut req)
                .and_then(|b| svc.link_supplier_product(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/suppliers/products/unlink") => {
            #[derive(Deserialize)]
            struct UnlinkReq {
                supplier_id: i64,
                product_id: i64,
            }
            read_json::<UnlinkReq>(&mut req)
                .and_then(|b| svc.unlink_supplier_product(&token, b.supplier_id, b.product_id))
                .map(|_| json!({"ok": true}))
        }
        (Method::Get, "/api/products/suppliers") => {
            let pid = query
                .get("product_id")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            svc.list_product_suppliers(&token, pid)
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/stock-purchases/void") => {
            read_json::<pos_core::models::VoidStockPurchaseRequest>(&mut req)
                .and_then(|b| svc.void_stock_purchase(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/stock-purchases/payments/void") => {
            read_json::<pos_core::models::VoidPaymentRequest>(&mut req)
                .and_then(|b| svc.void_stock_purchase_payment(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/expenses/payments/void") => {
            read_json::<pos_core::models::VoidPaymentRequest>(&mut req)
                .and_then(|b| svc.void_expense_payment(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/sales/payments/void") => {
            read_json::<pos_core::models::VoidPaymentRequest>(&mut req)
                .and_then(|b| svc.void_sale_payment(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Get, "/api/stock-purchases") => svc
            .list_stock_purchases(
                &token,
                query.get("search").map(|s| s.as_str()),
                query.get("from").map(|s| s.as_str()),
                query.get("to").map(|s| s.as_str()),
                query.get("limit").and_then(|s| s.parse().ok()).unwrap_or(200),
            )
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/stock-purchases/detail") => {
            let id = query.get("id").and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
            svc.get_stock_purchase(&token, id)
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/stock-purchases/create") => {
            read_json::<CreateStockPurchaseRequest>(&mut req)
                .and_then(|b| svc.create_stock_purchase(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/stock-purchases/payment") => {
            read_json::<RecordStockPurchasePaymentRequest>(&mut req)
                .and_then(|b| svc.record_stock_purchase_payment(&token, b))
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Get, "/api/stock-purchases/payments") => {
            let pid = query
                .get("purchase_id")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(0);
            svc.list_stock_purchase_payments(&token, pid)
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }

        // Shop Expenses (Admin Only)
        (Method::Get, "/api/expenses") => svc
            .list_expenses(
                &token,
                query.get("search").map(|s| s.as_str()),
                query.get("category").map(|s| s.as_str()),
                query.get("from").map(|s| s.as_str()),
                query.get("to").map(|s| s.as_str()),
                query.get("limit").and_then(|s| s.parse().ok()).unwrap_or(200),
            )
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/expenses/upsert") => read_json::<UpsertExpenseRequest>(&mut req)
            .and_then(|b| svc.upsert_expense(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/expenses/payment") => read_json::<RecordExpensePaymentRequest>(&mut req)
            .and_then(|b| svc.record_expense_payment(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/expenses/payments") => {
            let exp_id = query.get("expense_id").and_then(|s| s.parse().ok()).unwrap_or(0);
            svc.list_expense_payments(&token, exp_id)
                .and_then(|r| Ok(serde_json::to_value(r)?))
        }
        (Method::Post, "/api/expenses/delete") => read_json::<IdReq>(&mut req)
            .and_then(|b| svc.delete_expense(&token, b.id))
            .map(|_| json!({ "ok": true })),
        (Method::Get, "/api/expenses/export-csv") => svc
            .export_expenses_csv(
                &token,
                query.get("from").map(|s| s.as_str()),
                query.get("to").map(|s| s.as_str()),
            )
            .map(|csv| json!({ "csv": csv })),

        // Hold / Park Bills
        (Method::Get, "/api/held-bills") => svc
            .list_held_bills(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/held-bills/create") => read_json::<HoldBillRequest>(&mut req)
            .and_then(|b| svc.hold_bill(&token, b))
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/held-bills/delete") => read_json::<IdReq>(&mut req)
            .and_then(|b| svc.delete_held_bill(&token, b.id))
            .map(|_| json!({ "ok": true })),

        // Reports & Backup
        (Method::Get, "/api/reports/sales") => svc
            .get_sales_report(
                &token,
                query.get("from").map(|s| s.as_str()),
                query.get("to").map(|s| s.as_str()),
            )
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/backup") => read_json::<BackupReq>(&mut req)
            .and_then(|b| svc.backup_database(&token, &b.dest_dir))
            .map(|path| {
                log_event(svc.db_path(), "INFO", "BACKUP", &format!("Manual backup created: {}", path));
                json!({ "backup_path": path })
            }),
        (Method::Get, "/api/backups") => svc
            .list_backups(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/backups/config") => svc
            .get_backup_config(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/backups/pick-folder") => svc
            .require_super_admin_token(&token)
            .and_then(|_| {
                if ctx
                    .folder_picker_open
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
                {
                    return Err(PosError::Conflict(
                        "A folder selection dialog is already open.".into(),
                    ));
                }
                struct PickerGuard<'a>(&'a AtomicBool);
                impl<'a> Drop for PickerGuard<'a> {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _pg = PickerGuard(&ctx.folder_picker_open);
                match os_integration::pick_folder_dialog("Select Database Backup Folder", svc.db_path()) {
                    Ok(Some(path)) => Ok(json!({ "path": path, "cancelled": false })),
                    Ok(None) => Ok(json!({ "path": Value::Null, "cancelled": true })),
                    Err(e) => Err(PosError::Validation(e)),
                }
            }),
        (Method::Post, "/api/backups/config") => read_json::<SaveBackupConfigRequest>(&mut req)
            .and_then(|b| svc.save_backup_config(&token, b))
            .and_then(|r| {
                log_event(
                    svc.db_path(),
                    "INFO",
                    "BACKUP",
                    &format!(
                        "Backup schedule updated (auto={}, retention={}d, dir={})",
                        r.auto_enabled, r.retention_days, r.effective_dir
                    ),
                );
                Ok(serde_json::to_value(r)?)
            }),
        (Method::Post, "/api/backups/password") => read_json::<BackupPasswordReq>(&mut req)
            .and_then(|b| svc.set_backup_password(&token, &b.password, &b.backup_password))
            .and_then(|r| {
                log_event(svc.db_path(), "INFO", "BACKUP", "Backup password set");
                Ok(serde_json::to_value(r)?)
            }),
        (Method::Post, "/api/backups/restore") => read_json::<RestoreBackupRequest>(&mut req)
            .and_then(|b| {
                let name = b.filename.clone();
                svc.restore_database_with(&token, &b.filename, &b.password, b.backup_password.as_deref())
                    .map(|pre_path| {
                        log_event(
                            svc.db_path(),
                            "WARN",
                            "BACKUP",
                            &format!("Database restored from {} (pre-restore safety backup: {})", name, pre_path),
                        );
                        json!({ "ok": true, "pre_restore_backup": pre_path })
                    })
            }),
        (Method::Post, "/api/backups/delete") => read_json::<BackupFileReq>(&mut req)
            .and_then(|b| {
                let name = b.filename.clone();
                svc.delete_backup(&token, &b.filename).map(|_| {
                    log_event(svc.db_path(), "INFO", "BACKUP", &format!("Deleted backup file: {}", name));
                    json!({ "ok": true })
                })
            }),

        // Bug Reports & Feedback
        (Method::Get, "/api/feedback") => svc
            .list_feedback(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Post, "/api/feedback/submit") => read_json::<SubmitFeedbackRequest>(&mut req)
            .and_then(|b| svc.submit_feedback(&token, b))
            .and_then(|r| {
                log_event(
                    svc.db_path(),
                    "INFO",
                    "FEEDBACK",
                    &format!("New {} submitted by {}: {}", r.kind, r.username, r.title),
                );
                Ok(serde_json::to_value(r)?)
            }),
        (Method::Post, "/api/feedback/status") => read_json::<UpdateFeedbackStatusRequest>(&mut req)
            .and_then(|b| svc.update_feedback_status(&token, b))
            .map(|_| json!({ "ok": true })),
        (Method::Post, "/api/feedback/delete") => read_json::<IdReq>(&mut req)
            .and_then(|b| svc.delete_feedback(&token, b.id))
            .map(|_| json!({ "ok": true })),

        // Application Logs & User Activity Logs (Super Admin only)
        (Method::Get, "/api/activity-logs") => svc
            .list_activity_logs(
                &token,
                query.get("username").map(|s| s.as_str()),
                query.get("action").map(|s| s.as_str()),
                query.get("from").map(|s| s.as_str()),
                query.get("to").map(|s| s.as_str()),
                query.get("limit").and_then(|s| s.parse().ok()).unwrap_or(200),
            )
            .and_then(|r| Ok(serde_json::to_value(r)?)),
        (Method::Get, "/api/activity-logs/users") => svc
            .list_activity_usernames(&token)
            .and_then(|r| Ok(serde_json::to_value(r)?)),

        // Unhandled Exception / Error Report Queue (Task 5)
        (Method::Post, "/api/errors/report") => read_json::<CreateErrorReportRequest>(&mut req)
            .and_then(|mut b| {
                let is_authed = !token.trim().is_empty() && svc.get_session(&token).is_ok();
                if !is_authed && !allow_unauth_error_report() {
                    return Err(PosError::Conflict(
                        "Error report rate limit exceeded. Please sign in or wait before retrying.".into(),
                    ));
                }
                if svc.pending_error_reports(50).map(|v| v.len()).unwrap_or(0) >= 50 {
                    return Err(PosError::Conflict(
                        "Error report queue is full. Ask Super Admin to review pending reports.".into(),
                    ));
                }
                if b.system_info.trim().is_empty() {
                    b.system_info = collect_system_info();
                } else {
                    b.system_info = format!("{}\n{}", collect_system_info(), b.system_info.trim());
                }
                if b.log_excerpt.trim().is_empty() {
                    b.log_excerpt = read_recent_log_tail(svc.db_path(), 80);
                } else {
                    b.log_excerpt = scrub_sensitive_text(&b.log_excerpt);
                }
                let submit_now = b.submit_now;
                let tok_opt = if is_authed { Some(token.as_str()) } else { None };
                let created = svc.create_error_report(tok_opt, b)?;
                log_event(
                    svc.db_path(),
                    "ERROR",
                    "ERROR_REPORT",
                    &format!("Captured unhandled exception report #{}: {}", created.id, created.title),
                );
                let final_entry = if submit_now {
                    try_deliver_error_report(svc, &created)
                } else {
                    created
                };
                Ok(serde_json::to_value(final_entry)?)
            }),
        (Method::Get, "/api/errors/reports") => svc
            .list_error_reports(&token)
            .map(|r| {
                let (repo, eff_tok) = svc.load_issue_token_internal();
                let has_token = !eff_tok.is_empty() || env::var("POS_GITHUB_ISSUE_TOKEN").map(|v| !v.trim().is_empty()).unwrap_or(false);
                json!({
                    "repo": repo,
                    "has_issue_token": has_token,
                    "reports": r,
                })
            }),
        (Method::Post, "/api/errors/retry") => read_json::<IdReq>(&mut req)
            .and_then(|b| {
                let entry = svc.get_error_report_admin(&token, b.id)?;
                let updated = try_deliver_error_report(svc, &entry);
                Ok(serde_json::to_value(updated)?)
            }),
        (Method::Post, "/api/errors/delete") => read_json::<IdReq>(&mut req)
            .and_then(|b| svc.delete_error_report(&token, b.id))
            .map(|_| json!({ "ok": true })),
        (Method::Post, "/api/errors/open-url") => read_json::<OpenReleaseReq>(&mut req)
            .and_then(|b| {
                let _ = svc.get_session(&token)?;
                updater::open_github_issue_url(&b.url).map_err(PosError::Validation)?;
                Ok(json!({ "ok": true }))
            }),
        (Method::Post, "/api/errors/save-token") => read_json::<IssueTokenReq>(&mut req)
            .and_then(|b| {
                let _su = svc.require_super_admin_token(&token)?;
                let cur = svc.get_update_config(&token)?;
                let req_save = SaveUpdateConfigRequest {
                    repo: cur.repo,
                    auto_check: cur.auto_check,
                    github_token: None,
                    clear_token: false,
                    issue_github_token: if b.clear { None } else { Some(b.token) },
                    clear_issue_token: b.clear,
                    skipped_version: None,
                };
                let saved = svc.save_update_config(&token, req_save)?;
                log_event(
                    svc.db_path(),
                    "INFO",
                    "ERROR_REPORT",
                    if b.clear { "Cleared GitHub issue reporting token" } else { "Saved GitHub issue reporting token" },
                );
                Ok(json!({ "ok": true, "has_issue_token": saved.has_issue_token }))
            }),

        (Method::Get, "/api/logs") => svc.require_super_admin_token(&token).map(|_| {
            let max_lines: usize = query
                .get("lines")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(300)
                .clamp(20, 1500);
            let log_path = Path::new(svc.db_path())
                .parent()
                .map(|p| p.join("tilvosmartbills.log"))
                .unwrap_or_else(|| PathBuf::from("tilvosmartbills.log"));
            let raw = fs::read_to_string(&log_path).unwrap_or_default();
            let all_lines: Vec<&str> = raw.lines().collect();
            let start = all_lines.len().saturating_sub(max_lines);
            let tail = all_lines[start..].join("\n");
            json!({
                "path": log_path.to_string_lossy(),
                "total_lines": all_lines.len(),
                "showing_lines": all_lines.len().saturating_sub(start),
                "content": tail,
            })
        }),
        (Method::Post, "/api/logs/clear") => svc.require_super_admin_token(&token).map(|su| {
            let log_path = Path::new(svc.db_path())
                .parent()
                .map(|p| p.join("tilvosmartbills.log"))
                .unwrap_or_else(|| PathBuf::from("tilvosmartbills.log"));
            {
                let _g = LOG_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
                let _ = fs::write(&log_path, "");
            }
            let _ = svc.log_system_activity(
                &token,
                "LOGS_CLEAR",
                "logs",
                "tilvosmartbills.log",
                &format!("Application log cleared by {}", su.username),
            );
            log_event(svc.db_path(), "INFO", "LOGS", &format!("Log cleared by {}", su.username));
            json!({ "ok": true })
        }),

        // Software Updates
        (Method::Get, "/api/updates/status") => svc.get_session(&token).map(|(user, _)| {
            build_update_status(ctx, user.role.is_admin_or_above())
        }),
        (Method::Post, "/api/updates/check") => svc.get_update_config(&token).map(|_| {
            perform_update_check(ctx);
            build_update_status(ctx, true)
        }),
        (Method::Post, "/api/updates/settings") => read_json::<SaveUpdateConfigRequest>(&mut req)
            .and_then(|mut b| {
                let current = svc.get_update_config(&token)?;
                // Keep update source repository managed server-side
                b.repo = current.repo;
                b.github_token = None;
                b.clear_token = false;
                b.issue_github_token = None;
                b.clear_issue_token = false;
                svc.save_update_config(&token, b)
            })
            .map(|_| build_update_status(ctx, true)),
        (Method::Post, "/api/updates/skip") => read_json::<SkipVersionReq>(&mut req)
            .and_then(|b| {
                let v = b.version.clone();
                svc.set_update_skipped_version(&token, &b.version).map(|_| {
                    log_event(
                        svc.db_path(),
                        "INFO",
                        "UPDATE",
                        &if v.trim().is_empty() {
                            "Cleared skipped update version".to_string()
                        } else {
                            format!("Skipped update version v{}", v.trim())
                        },
                    );
                    build_update_status(ctx, true)
                })
            }),
        (Method::Post, "/api/updates/open-release") => read_json::<OpenReleaseReq>(&mut req)
            .and_then(|b| {
                let _ = svc.get_update_config(&token)?;
                updater::open_release_url(&b.url).map_err(PosError::Validation)?;
                Ok(json!({ "ok": true }))
            }),
        (Method::Post, "/api/updates/install") => svc.get_update_config(&token).and_then(|_| {
            if ctx
                .installing
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return Err(PosError::Conflict(
                    "An update installation is already in progress.".into(),
                ));
            }
            struct InstallGuard<'a> {
                flag: &'a AtomicBool,
                keep_locked: bool,
            }
            impl<'a> Drop for InstallGuard<'a> {
                fn drop(&mut self) {
                    if !self.keep_locked {
                        self.flag.store(false, Ordering::Release);
                    }
                }
            }
            let mut guard = InstallGuard {
                flag: &ctx.installing,
                keep_locked: false,
            };

            let db_log = svc.db_path().to_string();
            let (_, raw_token) = svc.load_update_config_internal();
            let release = ctx
                .update_state
                .lock()
                .ok()
                .and_then(|st| st.release.clone())
                .ok_or_else(|| {
                    log_event(&db_log, "WARN", "UPDATE", "Install rejected: no cached release check");
                    PosError::Validation("Please check for updates before installing.".into())
                })?;
            if !updater::is_newer_version(updater::APP_VERSION, &release.version) {
                log_event(
                    &db_log,
                    "INFO",
                    "UPDATE",
                    &format!("Install skipped: already running latest v{}", updater::APP_VERSION),
                );
                return Err(PosError::Validation("Already running the latest version.".into()));
            }
            let asset = release.asset.clone().ok_or_else(|| {
                log_event(
                    &db_log,
                    "ERROR",
                    "UPDATE",
                    &format!(
                        "Install failed: no matching asset for edition={}, arch={}",
                        updater::app_edition(),
                        updater::app_arch()
                    ),
                );
                PosError::Validation(
                    "No matching release binary found for this edition and architecture.".into(),
                )
            })?;
            log_event(
                &db_log,
                "INFO",
                "UPDATE",
                &format!(
                    "Starting update install v{} -> v{} (asset={}, expected_bytes={})",
                    updater::APP_VERSION,
                    release.version,
                    asset.name,
                    asset.size
                ),
            );
            let (path, bytes_len, elapsed_ms) = updater::download_release_asset(
                &asset,
                &release.version,
                &raw_token,
                svc.db_path(),
            )
            .map_err(|e| {
                log_event(&db_log, "ERROR", "UPDATE", &format!("Download failed: {}", e));
                PosError::Validation(e)
            })?;
            log_event(
                &db_log,
                "INFO",
                "UPDATE",
                &format!(
                    "Downloaded {} bytes in {} ms (PE check={}, saved={})",
                    bytes_len,
                    elapsed_ms,
                    if asset.is_exe { "OK" } else { "skipped-zip" },
                    path.to_string_lossy()
                ),
            );
            if asset.is_exe && cfg!(target_os = "windows") {
                let bat_path = updater::spawn_windows_self_update(&path, svc.db_path())
                    .map_err(|e| {
                        log_event(&db_log, "ERROR", "UPDATE", &format!("Failed to spawn updater script: {}", e));
                        PosError::Validation(e)
                    })?;
                guard.keep_locked = true;
                log_event(
                    &db_log,
                    "INFO",
                    "UPDATE",
                    &format!(
                        "Spawned updater script {} (pid={}); exiting in 650ms for restart",
                        bat_path.to_string_lossy(),
                        std::process::id()
                    ),
                );
                let exit_log = db_log.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(650));
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    while ACTIVE_REQUESTS.load(Ordering::Acquire) > 0 && std::time::Instant::now() < deadline {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    log_event(&exit_log, "INFO", "SYSTEM", "Exiting old process for update handoff");
                    std::process::exit(0);
                });
                Ok(json!({
                    "ok": true,
                    "installing": true,
                    "boot_id": ctx.boot_id,
                    "target_version": release.version,
                    "downloaded_path": path.to_string_lossy(),
                    "message": format!("Update v{} downloaded. Restarting Tilvo Smart Bills to install...", release.version),
                }))
            } else {
                log_event(
                    &db_log,
                    "INFO",
                    "UPDATE",
                    &format!("Downloaded update package to {} (manual apply on non-Windows/zip)", path.to_string_lossy()),
                );
                Ok(json!({
                    "ok": true,
                    "installing": false,
                    "target_version": release.version,
                    "downloaded_path": path.to_string_lossy(),
                    "message": format!("Downloaded {} to {}. Automatic restart-replace runs on Windows .exe builds.", asset.name, path.to_string_lossy()),
                }))
            }
        }),

        _ => Err(PosError::NotFound(format!("Unknown endpoint: {}", path))),
    });

    let resp = match result {
        Some(Ok(val)) => json_response(200, val),
        Some(Err(e)) => error_response(svc.db_path(), e),
        None => json_response(
            500,
            json!({ "error": "Something went wrong inside the app. Check whether your last change was saved before trying again." }),
        ),
    };
    let _ = req.respond(resp);
}

fn add_static_security_headers(
    mut resp: Response<std::io::Cursor<Vec<u8>>>,
    mime: &str,
) -> Response<std::io::Cursor<Vec<u8>>> {
    resp = resp.with_header(
        Header::from_bytes(&b"X-Content-Type-Options"[..], &b"nosniff"[..]).unwrap(),
    );
    if mime.starts_with("text/html") {
        resp = resp
            .with_header(Header::from_bytes(&b"X-Frame-Options"[..], &b"DENY"[..]).unwrap())
            .with_header(
                Header::from_bytes(&b"Content-Security-Policy"[..], HTML_CSP.as_bytes()).unwrap(),
            );
    }
    resp
}

fn serve_static(req: Request, frontend_dir: Option<&Path>, path: &str) {
    let rel = if path == "/" || path.is_empty() {
        "index.html"
    } else {
        path.trim_start_matches('/')
    };
    // Prevent directory traversal
    if rel.contains("..") || rel.contains('\\') || rel.contains('\0') {
        let _ = req.respond(Response::from_string("Forbidden").with_status_code(403));
        return;
    }
    if let Some(fd) = frontend_dir {
        if let Ok(fd_canon) = fs::canonicalize(fd) {
            let file_path = fd_canon.join(rel);
            let target = if file_path.is_file() {
                file_path
            } else {
                fd_canon.join("index.html")
            };
            if let Ok(target_canon) = fs::canonicalize(&target) {
                if target_canon.starts_with(&fd_canon) {
                    if let Ok(bytes) = fs::read(&target_canon) {
                        let mime = mime_for(&target_canon);
                        let ct = Header::from_bytes(&b"Content-Type"[..], mime.as_bytes()).unwrap();
                        let resp = add_static_security_headers(
                            Response::from_data(bytes).with_header(ct),
                            mime,
                        );
                        let _ = req.respond(resp);
                        return;
                    }
                }
            }
        }
    }
    if let Some((bytes, mime)) = embedded_asset(rel).or_else(|| embedded_asset("index.html")) {
        let ct = Header::from_bytes(&b"Content-Type"[..], mime.as_bytes()).unwrap();
        let resp = add_static_security_headers(Response::from_data(bytes).with_header(ct), mime);
        let _ = req.respond(resp);
    } else {
        let _ = req.respond(Response::from_string("Frontend files not found").with_status_code(404));
    }
}

#[cfg(target_os = "windows")]
fn prepare_browser_profile(db_path: &str) -> PathBuf {
    let profile_dir = Path::new(db_path)
        .parent()
        .map(|p| p.join("app-profile"))
        .unwrap_or_else(|| PathBuf::from("app-profile"));
    let default_dir = profile_dir.join("Default");
    let _ = fs::create_dir_all(&default_dir);

    // Ensure Chrome/Edge skips first-run wizard on Win7 Chrome 109 / Edge
    let first_run = profile_dir.join("First Run");
    if !first_run.exists() {
        let _ = fs::write(&first_run, b"");
    }

    // Suppress password-save, autofill, translate, and crash-restore popups while keeping
    // any other user preferences (such as selected printer / page size) intact.
    let prefs_path = default_dir.join("Preferences");
    let mut prefs: serde_json::Value = if prefs_path.is_file() {
        match fs::read_to_string(&prefs_path)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .filter(|v| v.is_object())
        {
            Some(v) => v,
            None => return profile_dir, // Avoid wiping unreadable/locked Preferences
        }
    } else {
        json!({})
    };

    if let Some(obj) = prefs.as_object_mut() {
        obj.insert("credentials_enable_service".to_string(), json!(false));
        obj.insert("credentials_enable_autosignin".to_string(), json!(false));
        if !obj.get("autofill").map(|v| v.is_object()).unwrap_or(false) {
            obj.insert("autofill".to_string(), json!({}));
        }
        if let Some(a) = obj.get_mut("autofill").and_then(|v| v.as_object_mut()) {
            a.insert("profile_enabled".to_string(), json!(false));
            a.insert("credit_card_enabled".to_string(), json!(false));
        }
        if !obj.get("translate").map(|v| v.is_object()).unwrap_or(false) {
            obj.insert("translate".to_string(), json!({}));
        }
        if let Some(t) = obj.get_mut("translate").and_then(|v| v.as_object_mut()) {
            t.insert("enabled".to_string(), json!(false));
        }
        if !obj.get("profile").map(|v| v.is_object()).unwrap_or(false) {
            obj.insert("profile".to_string(), json!({}));
        }
        if let Some(p) = obj.get_mut("profile").and_then(|v| v.as_object_mut()) {
            p.insert("password_manager_enabled".to_string(), json!(false));
            p.insert("exit_type".to_string(), json!("Normal"));
            p.insert("exited_cleanly".to_string(), json!(true));
        }
        if !obj.get("browser").map(|v| v.is_object()).unwrap_or(false) {
            obj.insert("browser".to_string(), json!({}));
        }
        if let Some(b) = obj.get_mut("browser").and_then(|v| v.as_object_mut()) {
            b.insert("check_default_browser".to_string(), json!(false));
        }
    }
    let tmp_prefs = default_dir.join(format!(
        "Preferences.{}.tmp",
        pos_core::security::random_hex(4)
    ));
    if fs::write(&tmp_prefs, prefs.to_string()).is_ok() {
        if fs::rename(&tmp_prefs, &prefs_path).is_err() {
            let _ = fs::remove_file(&tmp_prefs);
        }
    }

    profile_dir
}

#[cfg(target_os = "windows")]
fn launch_app_window(url: &str, db_path: &str) {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let profile_dir = prepare_browser_profile(db_path);
    let url_arg = format!("--app={}", url);
    let user_data_arg = format!("--user-data-dir={}", profile_dir.to_string_lossy());
    let flags = [
        url_arg.as_str(),
        user_data_arg.as_str(),
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-infobars",
        "--disable-session-crashed-bubble",
        "--hide-crash-restore-bubble",
        "--disable-features=Translate,TranslateUI,AutofillServerCommunication,OptimizationHints,MediaRouter",
        "--disable-extensions",
        "--disable-sync",
        "--disable-notifications",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-save-password-bubble",
        "--disable-pinch",
        "--overscroll-history-navigation=0",
        "--window-size=1280,700",
        "--start-maximized",
    ];
    let mut chrome_paths = vec![
        PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
        PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
    ];
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let trimmed = local.trim();
        if !trimmed.is_empty() {
            chrome_paths.push(
                PathBuf::from(trimmed)
                    .join("Google")
                    .join("Chrome")
                    .join("Application")
                    .join("chrome.exe"),
            );
        }
    }
    for p in &chrome_paths {
        if p.is_file() {
            if Command::new(p).args(flags).spawn().is_ok() {
                return;
            }
        }
    }
    let _ = Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

#[cfg(not(target_os = "windows"))]
fn launch_app_window(_url: &str, _db_path: &str) {}

fn sanitize_log_field(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

fn log_event(db_path: &str, level: &str, category: &str, msg: &str) {
    use std::io::Write;
    const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
    let log_path = Path::new(db_path)
        .parent()
        .map(|p| p.join("tilvosmartbills.log"))
        .unwrap_or_else(|| PathBuf::from("tilvosmartbills.log"));
    let iso = updater::now_iso_utc();
    let ts = iso.replace('T', " ").trim_end_matches('Z').to_string();
    let lvl: String = format!("{:<5}", sanitize_log_field(level).to_ascii_uppercase())
        .chars()
        .take(5)
        .collect();
    let cat: String = format!("{:<8}", sanitize_log_field(category).to_ascii_uppercase())
        .chars()
        .take(8)
        .collect();
    let clean_msg = sanitize_log_field(msg);
    let line = format!("{} UTC | [{}] | [{}] | {}", ts, lvl, cat, clean_msg);
    {
        let _g = LOG_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(parent) = log_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(meta) = fs::metadata(&log_path) {
            if meta.len() >= MAX_LOG_BYTES {
                let rotated = log_path.with_extension("log.1");
                let _ = fs::remove_file(&rotated);
                let _ = fs::rename(&log_path, &rotated);
            }
        }
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            let _ = writeln!(f, "{}", line);
        }
    }
    #[cfg(not(target_os = "windows"))]
    println!("{}", line);
}

fn app_dir_name() -> &'static str {
    if cfg!(feature = "demo") {
        "TilvoSmartBillsDemo"
    } else {
        "TilvoSmartBills"
    }
}

fn default_db_path() -> String {
    let dir_name = app_dir_name();
    if cfg!(target_os = "windows") {
        for var in ["LOCALAPPDATA", "APPDATA", "USERPROFILE"] {
            if let Ok(base) = env::var(var) {
                let trimmed = base.trim();
                if !trimmed.is_empty() {
                    return PathBuf::from(trimmed)
                        .join(dir_name)
                        .join("retail_pos.db.enc")
                        .to_string_lossy()
                        .to_string();
                }
            }
        }
        if let Ok(exe) = env::current_exe() {
            if let Some(dir) = exe.parent() {
                return dir.join("data").join("retail_pos.db.enc").to_string_lossy().to_string();
            }
        }
    } else {
        if let Ok(xdg) = env::var("XDG_DATA_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join(dir_name)
                    .join("retail_pos.db.enc")
                    .to_string_lossy()
                    .to_string();
            }
        }
        if let Ok(home) = env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join(".local")
                    .join("share")
                    .join(dir_name)
                    .join("retail_pos.db.enc")
                    .to_string_lossy()
                    .to_string();
            }
        }
    }
    "data/retail_pos.db.enc".to_string()
}

fn instance_file_path(db_path: &str) -> PathBuf {
    Path::new(db_path)
        .parent()
        .map(|p| p.join(".instance"))
        .unwrap_or_else(|| PathBuf::from(".instance"))
}

fn try_reopen_existing(db_path: &str, no_open: bool) -> bool {
    use std::io::{Read, Write};
    let inst_path = instance_file_path(db_path);
    let Ok(txt) = fs::read_to_string(&inst_path) else {
        return false;
    };
    let mut parts = txt.trim().splitn(2, '|');
    let (Some(port_str), Some(key)) = (parts.next(), parts.next()) else {
        return false;
    };
    let Ok(port) = port_str.parse::<u16>() else {
        return false;
    };
    let addr = format!("127.0.0.1:{}", port);
    let Ok(sock_addr) = addr.parse() else {
        return false;
    };
    let Ok(mut stream) =
        std::net::TcpStream::connect_timeout(&sock_addr, std::time::Duration::from_millis(300))
    else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(400)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(400)));
    // Confirm the listener is actually Tilvo Smart Bills before launching with ?k=
    let probe = format!(
        "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nCookie: tilvosmartbills_app={}\r\nConnection: close\r\n\r\n",
        port, key
    );
    if stream.write_all(probe.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 1024];
    let n = stream.read(&mut buf).unwrap_or(0);
    let resp_str = String::from_utf8_lossy(&buf[..n]);
    if !resp_str.contains("\"ok\":true") || !resp_str.contains("\"app_version\"") {
        return false;
    }
    let auth_url = format!("http://127.0.0.1:{}/?k={}", port, key);
    log_event(
        db_path,
        "INFO",
        "SYSTEM",
        &format!("Existing instance active on port {} - reopening app window", port),
    );
    if !no_open && cfg!(target_os = "windows") {
        launch_app_window(&auth_url, db_path);
    }
    true
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let no_open = args.iter().any(|a| a == "--no-open");
    let refresh_shortcut = args.iter().any(|a| a == "--refresh-shortcut");
    let disable_lock = env::var("POS_DISABLE_APP_LOCK")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let disable_os_reg = env::var("POS_DISABLE_OS_REGISTER")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let db_path = env::var("POS_DB_PATH").unwrap_or_else(|_| default_db_path());
    let frontend_dir = resolve_frontend_dir();

    // If a background Tilvo Smart Bills instance is already active, reopen its window cleanly.
    if try_reopen_existing(&db_path, no_open) {
        return;
    }

    let bind_addr = match env::var("POS_PORT") {
        Ok(p) if !p.trim().is_empty() => format!("127.0.0.1:{}", p.trim()),
        _ => "127.0.0.1:0".to_string(),
    };

    let mut server = match Server::http(&bind_addr) {
        Ok(s) => s,
        Err(e) => {
            log_event(&db_path, "ERROR", "SYSTEM", &format!("Failed to bind {}: {}", bind_addr, e));
            fatal_startup("Tilvo Smart Bills could not start its billing server. Restart the computer and open the app again.", &e.to_string());
        }
    };

    let port = server
        .server_addr()
        .to_ip()
        .map(|a| a.port())
        .unwrap_or(8088);
    let app_key = pos_core::security::random_hex(24);
    let base_url = format!("http://127.0.0.1:{}", port);
    let launch_url = if disable_lock {
        base_url.clone()
    } else {
        format!("{}/?k={}", base_url, app_key)
    };

    let svc = open_database(&db_path, no_open, args.iter().any(|a| a == "--recover"));

    // Persist instance port + launch key in user AppData for single-instance relaunch
    let inst_path = instance_file_path(&db_path);
    if let Some(parent) = inst_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if fs::write(&inst_path, format!("{}|{}", port, app_key)).is_ok() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&inst_path, fs::Permissions::from_mode(0o600));
        }
    }

    let exe_str = env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    log_event(
        &db_path,
        "INFO",
        "SYSTEM",
        &format!(
            "Tilvo Smart Bills v{} started (edition={}, arch={}, pid={}, port={}, app_lock={}, refresh_shortcut={})",
            updater::APP_VERSION,
            updater::app_edition(),
            updater::app_arch(),
            std::process::id(),
            port,
            !disable_lock,
            refresh_shortcut
        ),
    );
    log_event(&db_path, "INFO", "SYSTEM", &format!("Executable: {}", exe_str));
    log_event(&db_path, "INFO", "SYSTEM", &format!("Database: {}", svc.db_path()));
    log_event(
        &db_path,
        "INFO",
        "SYSTEM",
        &format!(
            "Frontend: {}",
            frontend_dir
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "Embedded (standalone .exe)".to_string())
        ),
    );

    let boot_id = pos_core::security::random_hex(12);
    let (init_update_cfg, _) = svc.load_update_config_internal();
    let update_state = updater::new_shared_state(init_update_cfg.last_checked.clone());
    let ctx = Arc::new(AppCtx {
        svc: Arc::clone(&svc),
        update_state,
        boot_id,
        installing: AtomicBool::new(false),
        folder_picker_open: AtomicBool::new(false),
    });

    // Ingest any lock-free crash report captured by the panic hook during a previous run
    {
        let crash_path = Path::new(&db_path)
            .parent()
            .map(|p| p.join("crash.log"))
            .unwrap_or_else(|| PathBuf::from("crash.log"));
        if crash_path.is_file() {
            if let Ok(raw) = fs::read_to_string(&crash_path) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    let _ = svc.create_error_report(
                        None,
                        CreateErrorReportRequest {
                            title: format!(
                                "Previous crash panic: {}",
                                trimmed.lines().next().unwrap_or("panic").chars().take(100).collect::<String>()
                            ),
                            exception_msg: scrub_sensitive_text(trimmed),
                            stack_or_context: "Ingested from lock-free crash.log on startup".to_string(),
                            source: "backend".to_string(),
                            system_info: collect_system_info(),
                            log_excerpt: read_recent_log_tail(&db_path, 80),
                            submit_now: false,
                        },
                    );
                    log_event(&db_path, "WARN", "PANIC", "Ingested prior crash.log into error report queue");
                }
            }
            let _ = fs::remove_file(&crash_path);
        }
    }

    if init_update_cfg.auto_check {
        let ctx_bg = Arc::clone(&ctx);
        std::thread::spawn(move || {
            // Delay briefly so initial UI paint is never delayed on slow Win7 hardware
            std::thread::sleep(std::time::Duration::from_millis(1200));
            perform_update_check(&ctx_bg);
        });
    } else {
        log_event(&db_path, "INFO", "UPDATE", "Automatic startup update check is disabled");
    }

    // Lock-free panic hook: never lock PosService::conn or LOG_MUTEX inside a panic handler!
    {
        let crash_path = Path::new(&db_path)
            .parent()
            .map(|p| p.join("crash.log"))
            .unwrap_or_else(|| PathBuf::from("crash.log"));
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            use std::io::Write;
            let msg = format!("{}\n", info);
            if let Some(parent) = crash_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&crash_path) {
                let _ = f.write_all(msg.as_bytes());
                let _ = f.flush();
            }
            default_hook(info);
        }));
    }

    // Background retry worker for queued unhandled exception reports (checks every 5 min)
    {
        let svc_err = Arc::clone(&svc);
        let err_log = db_path.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(30));
            loop {
                if let Some(Ok(pending)) =
                    guarded(&err_log, "error report queue", || svc_err.pending_error_reports(10))
                {
                    if !pending.is_empty() && updater::check_internet_connected() {
                        log_event(
                            &err_log,
                            "INFO",
                            "ERROR_REPORT",
                            &format!("Internet connected - retrying {} queued error report(s)", pending.len()),
                        );
                        for report in pending {
                            let updated = guarded(&err_log, "error report delivery", || {
                                try_deliver_error_report(&svc_err, &report)
                            });
                            // If still manual (no token), don't loop forever
                            if updated.map_or(true, |u| u.status == "manual") {
                                break;
                            }
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(5 * 60));
            }
        });
    }

    // Daily scheduled encrypted backup thread (checks shortly after startup, then every 15 min)
    {
        let svc_bk = Arc::clone(&svc);
        let db_log = db_path.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            loop {
                // A crash here must not stop later daily backups.
                match guarded(&db_log, "scheduled backup", || svc_bk.run_scheduled_backup_if_due())
                    .unwrap_or(Ok(None))
                {
                    Ok(Some(path)) => log_event(&db_log, "INFO", "BACKUP", &format!("Scheduled daily backup created: {}", path)),
                    Ok(None) => {}
                    Err(e) => log_event(&db_log, "ERROR", "BACKUP", &format!("Scheduled daily backup error: {}", e)),
                }
                std::thread::sleep(std::time::Duration::from_secs(15 * 60));
            }
        });
    }

    if (!no_open || refresh_shortcut) && !disable_os_reg {
        let reg_db = db_path.clone();
        std::thread::spawn(move || {
            match os_integration::ensure_os_app_registration(
                &reg_db,
                updater::APP_VERSION,
                refresh_shortcut,
            ) {
                Ok(Some(msg)) => log_event(&reg_db, "INFO", "OS", &msg),
                Ok(None) => log_event(&reg_db, "INFO", "OS", "OS app registration already up to date"),
                Err(e) => log_event(&reg_db, "WARN", "OS", &format!("OS app registration skipped: {}", e)),
            }
        });
    }

    if !no_open && cfg!(target_os = "windows") {
        let open_url = launch_url.clone();
        let open_db = db_path.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(450));
            log_event(&open_db, "INFO", "SYSTEM", "Launching desktop app window");
            launch_app_window(&open_url, &open_db);
        });
    }

    let key_arc = Arc::new(app_key);

    loop {
        let mut last_check = std::time::Instant::now();
        loop {
            if last_check.elapsed() >= LISTENER_CHECK_EVERY {
                if !is_listening(port) {
                    break;
                }
                last_check = std::time::Instant::now();
            }
            let req = match server.recv_timeout(LISTENER_CHECK_EVERY) {
                Ok(Some(r)) => r,
                Ok(None) => continue,
                Err(_) => break,
            };
            let active = ACTIVE_REQUESTS.fetch_add(1, Ordering::AcqRel);
            if active >= MAX_CONCURRENT_REQUESTS {
                ACTIVE_REQUESTS.fetch_sub(1, Ordering::AcqRel);
                let _ = req.respond(json_response(
                    503,
                    json!({ "error": "Server busy, please retry" }),
                ));
                continue;
            }
            let ctx_c = Arc::clone(&ctx);
            let fd_c = frontend_dir.clone();
            let key_c = Arc::clone(&key_arc);
            let guard = RequestGuard;
            // If Windows cannot start a thread, only this request fails; the server keeps running.
            let spawned = std::thread::Builder::new().spawn(move || {
                let _guard = guard;
                let url = req.url().to_string();
                let (path, query) = parse_query(&url);

                if !disable_lock {
                    if !is_allowed_origin(&req, port) {
                        let _ = req.respond(forbidden_page());
                        return;
                    }
                    // One-time key handoff from desktop launcher -> HttpOnly; SameSite=Strict cookie
                    if path == "/" {
                        if let Some(k) = query.get("k") {
                            if ct_eq(k, &key_c) {
                                let cookie = Header::from_bytes(
                                    &b"Set-Cookie"[..],
                                    format!(
                                        "tilvosmartbills_app={}; HttpOnly; SameSite=Strict; Path=/",
                                        key_c
                                    )
                                    .as_bytes(),
                                )
                                .unwrap();
                                let loc = Header::from_bytes(&b"Location"[..], &b"/"[..]).unwrap();
                                let _ = req.respond(
                                    Response::from_data(Vec::<u8>::new())
                                        .with_status_code(StatusCode(302))
                                        .with_header(cookie)
                                        .with_header(loc),
                                );
                                return;
                            }
                        }
                    }
                    let supplied = extract_cookie(&req, "tilvosmartbills_app");
                    if !ct_eq(&supplied, &key_c) {
                        if path.starts_with("/api/") {
                            let _ = req.respond(json_response(
                                403,
                                json!({ "error": "Access restricted to Tilvo Smart Bills app" }),
                            ));
                        } else {
                            let _ = req.respond(forbidden_page());
                        }
                        return;
                    }
                }

                if path.starts_with("/api/") {
                    handle_api(&ctx_c, req, path, query);
                } else {
                    serve_static(req, fd_c.as_deref(), path);
                }
            });
            if let Err(e) = spawned {
                log_event(&db_path, "ERROR", "SYSTEM", &format!("Could not start a request thread: {}", e));
            }
        }
        // The HTTP library stops accepting for good after one failure (for example when Windows
        // runs out of sockets), and sometimes without reporting it. Billing must carry on.
        log_event(&db_path, "ERROR", "SYSTEM", "Billing server stopped listening; restarting it");
        drop(server);
        server = match rebind(&format!("127.0.0.1:{}", port)) {
            Ok(s) => s,
            Err(e) => {
                log_event(&db_path, "ERROR", "SYSTEM", &format!("Could not listen again: {}", e));
                fatal_startup("Tilvo Smart Bills lost its connection on this computer. Saved bills are safe. Open the app again.", &e.to_string());
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames_never_leave_in_error_reports() {
        let log = "a | Failed sign-in attempt (user=p@ss) word, x): bad\n\
                   b | User signed in (user=ravi, role=admin)\n\
                   c | User signed out (user=ravi)\n\
                   d | Initial store setup completed (owner=ravi)\n\
                   e | New bug submitted by ravi: ravi says hi\n\
                   f | Log cleared by ravi\n\
                   g | Application log cleared by ravi\n\
                   h | Scheduled daily backup created";
        let out = hide_usernames(log);
        assert!(!out.contains("ravi") && !out.contains("p@ss") && !out.contains("word"), "{}", out);
        assert_eq!(out.lines().count(), 8);
        assert!(out.ends_with("h | Scheduled daily backup created"));
    }

    #[test]
    fn guarded_survives_a_panic_and_logs_it() {
        let dir = env::temp_dir().join(format!("tilvo-guard-{}", std::process::id()));
        let db = dir.join("pos.db").to_string_lossy().to_string();
        assert_eq!(guarded(&db, "ok", || 7), Some(7));
        assert_eq!(guarded(&db, "test job", || -> i32 { panic!("boom") }), None);
        let log = fs::read_to_string(dir.join("tilvosmartbills.log")).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(log.contains("Recovered from a crash in test job"));
    }
}
