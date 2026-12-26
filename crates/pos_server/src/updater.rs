use serde::Serialize;
use serde_json::Value;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn app_edition() -> &'static str {
    if cfg!(feature = "demo") {
        "demo"
    } else {
        "retail"
    }
}

pub fn app_arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "x86") {
        "x86"
    } else {
        std::env::consts::ARCH
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    pub api_url: String,
    pub is_exe: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub name: String,
    pub body: String,
    pub published_at: String,
    pub html_url: String,
    pub asset: Option<ReleaseAsset>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateRuntimeState {
    pub checking: bool,
    pub release: Option<ReleaseInfo>,
    pub error: Option<String>,
    pub last_checked: String,
}

pub type SharedUpdateState = Arc<Mutex<UpdateRuntimeState>>;

pub fn new_shared_state(last_checked: String) -> SharedUpdateState {
    Arc::new(Mutex::new(UpdateRuntimeState {
        checking: false,
        release: None,
        error: None,
        last_checked,
    }))
}

/// Formats the current UTC time as YYYY-MM-DDTHH:MM:SSZ without extra dependencies.
pub fn now_iso_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let hour = tod / 3600;
    let min = (tod % 3600) / 60;
    let sec = tod % 60;

    // Howard Hinnant civil-from-days algorithm
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year, m, d, hour, min, sec
    )
}

/// Parses a version tag like "v1.2.3" or "1.2.3-beta.1" into (major, minor, patch, is_stable).
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let s = raw.trim().trim_start_matches('v').trim_start_matches('V');
    if s.is_empty() {
        return None;
    }
    let (core, is_stable) = match s.split_once('-') {
        Some((c, _)) => (c, false),
        None => (s, true),
    };
    let core = core.split('+').next().unwrap_or(core);
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, is_stable))
}

pub fn normalize_version(raw: &str) -> String {
    match parse_semver(raw) {
        Some((maj, min, pat, stable)) => {
            if stable {
                format!("{}.{}.{}", maj, min, pat)
            } else {
                raw.trim()
                    .trim_start_matches('v')
                    .trim_start_matches('V')
                    .to_string()
            }
        }
        None => raw.trim().to_string(),
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let Some((cmaj, cmin, cpat, cstable)) = parse_semver(current) else {
        return false;
    };
    let Some((nmaj, nmin, npat, nstable)) = parse_semver(candidate) else {
        return false;
    };
    if (nmaj, nmin, npat) != (cmaj, cmin, cpat) {
        return (nmaj, nmin, npat) > (cmaj, cmin, cpat);
    }
    // Stable release is newer than same-number prerelease
    nstable && !cstable
}

pub fn preferred_asset_names(is_demo: bool, arch: &str) -> Vec<&'static str> {
    match (is_demo, arch) {
        (false, "x64") => vec!["TilvoSmartBills.exe", "TilvoSmartBills-win7-x64.zip"],
        (false, "x86") => vec!["TilvoSmartBills-x86.exe", "TilvoSmartBills-win7-x86.zip"],
        (true, "x64") => vec!["TilvoSmartBills-Demo.exe", "TilvoSmartBills-Demo-win7-x64.zip"],
        (true, "x86") => vec!["TilvoSmartBills-Demo-x86.exe", "TilvoSmartBills-Demo-win7-x86.zip"],
        (false, _) => vec!["TilvoSmartBills.exe", "TilvoSmartBills-win7-x64.zip"],
        (true, _) => vec!["TilvoSmartBills-Demo.exe", "TilvoSmartBills-Demo-win7-x64.zip"],
    }
}

pub fn pick_release_asset(assets: &[Value], is_demo: bool, arch: &str) -> Option<ReleaseAsset> {
    let preferred = preferred_asset_names(is_demo, arch);
    for want in preferred {
        for a in assets {
            let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.eq_ignore_ascii_case(want) {
                let browser_download_url = a
                    .get("browser_download_url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let api_url = a
                    .get("url")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let size = a.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                let is_exe = name.to_ascii_lowercase().ends_with(".exe");
                return Some(ReleaseAsset {
                    name: name.to_string(),
                    size,
                    browser_download_url,
                    api_url,
                    is_exe,
                });
            }
        }
    }
    None
}

pub fn is_safe_release_url(url: &str) -> bool {
    let u = url.trim();
    if u.starts_with("https://github.com/") || u.starts_with("https://api.github.com/") {
        return true;
    }
    if let Ok(base) = env::var("POS_GITHUB_API_BASE") {
        let trimmed = base.trim().trim_end_matches('/');
        if trimmed.starts_with("http://127.0.0.1:") && u.starts_with(trimmed) {
            return true;
        }
    }
    false
}

fn github_api_base() -> String {
    env::var("POS_GITHUB_API_BASE")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "https://api.github.com".to_string())
}

pub fn check_latest_release(repo: &str, token: &str) -> Result<ReleaseInfo, String> {
    let clean_repo = repo.trim().trim_matches('/');
    if clean_repo.is_empty() || !clean_repo.contains('/') {
        return Err("Invalid GitHub repository setting (expected owner/repo).".to_string());
    }
    let url = format!("{}/repos/{}/releases/latest", github_api_base(), clean_repo);
    let mut req = minreq::get(&url)
        .with_header("User-Agent", format!("TilvoSmartBills/{}", APP_VERSION))
        .with_header("Accept", "application/vnd.github+json")
        .with_header("X-GitHub-Api-Version", "2022-11-28")
        .with_timeout(12);
    if !token.trim().is_empty() {
        req = req.with_header("Authorization", format!("Bearer {}", token.trim()));
    }

    let resp = req.send().map_err(|e| {
        format!(
            "Could not reach GitHub (offline or blocked): {}",
            e.to_string().chars().take(120).collect::<String>()
        )
    })?;

    match resp.status_code {
        200 => {}
        404 => {
            return Err("No GitHub release found yet (or private repository needs a token).".to_string());
        }
        401 => {
            return Err("GitHub token was rejected (HTTP 401). Check your token in Settings.".to_string());
        }
        403 => {
            return Err("GitHub access denied or rate-limited (HTTP 403). Add a token if private.".to_string());
        }
        code => {
            return Err(format!("GitHub returned unexpected status HTTP {}.", code));
        }
    }

    let text = resp
        .as_str()
        .map_err(|_| "Invalid UTF-8 response from GitHub.".to_string())?;
    let val: Value =
        serde_json::from_str(text).map_err(|_| "Invalid JSON response from GitHub.".to_string())?;

    let tag_name = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if tag_name.is_empty() || parse_semver(&tag_name).is_none() {
        return Err("Latest GitHub release does not have a valid semantic version tag (e.g. v1.0.1).".to_string());
    }

    let version = normalize_version(&tag_name);
    let name = val
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("Tilvo Smart Bills v{}", version));
    let raw_body = val
        .get("body")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let body: String = raw_body.chars().take(4000).collect();
    let published_at = val
        .get("published_at")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let html_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let assets = val
        .get("assets")
        .and_then(|v| v.as_array())
        .map(|v| v.as_slice())
        .unwrap_or(&[]);
    let asset = pick_release_asset(assets, cfg!(feature = "demo"), app_arch());

    Ok(ReleaseInfo {
        tag_name,
        version,
        name,
        body,
        published_at,
        html_url,
        asset,
    })
}

pub fn updates_dir(db_path: &str) -> PathBuf {
    Path::new(db_path)
        .parent()
        .map(|p| p.join("updates"))
        .unwrap_or_else(|| PathBuf::from("updates"))
}

pub fn download_release_asset(
    asset: &ReleaseAsset,
    version: &str,
    token: &str,
    db_path: &str,
) -> Result<PathBuf, String> {
    let use_api = !token.trim().is_empty() && !asset.api_url.is_empty();
    let download_url = if use_api {
        &asset.api_url
    } else {
        &asset.browser_download_url
    };
    if download_url.is_empty() || !is_safe_release_url(download_url) {
        return Err("Refused unsafe or empty download URL.".to_string());
    }

    let mut req = minreq::get(download_url)
        .with_header("User-Agent", format!("TilvoSmartBills/{}", APP_VERSION))
        .with_header(
            "Accept",
            if use_api {
                "application/octet-stream"
            } else {
                "*/*"
            },
        )
        .with_timeout(120);
    if use_api {
        req = req.with_header("Authorization", format!("Bearer {}", token.trim()));
    }

    let resp = req.send().map_err(|e| {
        format!(
            "Failed to download update: {}",
            e.to_string().chars().take(120).collect::<String>()
        )
    })?;
    if resp.status_code != 200 {
        return Err(format!("Asset download failed (HTTP {}).", resp.status_code));
    }

    let bytes = resp.as_bytes();
    if bytes.is_empty() {
        return Err("Downloaded update file is empty.".to_string());
    }
    if bytes.len() > 100 * 1024 * 1024 {
        return Err("Downloaded update file exceeds 100 MB safety limit.".to_string());
    }
    if asset.is_exe && (bytes.len() < 2 || &bytes[..2] != b"MZ") {
        return Err("Downloaded .exe failed Windows PE header check.".to_string());
    }

    let dir = updates_dir(db_path);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create updates folder: {}", e))?;
    let safe_ver: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .collect();
    let ext = if asset.is_exe { "exe" } else { "zip" };
    let target = dir.join(format!("TilvoSmartBills-{}.{}", safe_ver, ext));
    let part = dir.join(format!("TilvoSmartBills-{}.{}.part", safe_ver, ext));

    fs::write(&part, bytes).map_err(|e| format!("Failed to write update file: {}", e))?;
    fs::rename(&part, &target).map_err(|e| format!("Failed to finalize update file: {}", e))?;

    Ok(target)
}

#[cfg(target_os = "windows")]
pub fn spawn_windows_self_update(downloaded_exe: &Path, db_path: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const DETACHED_PROCESS: u32 = 0x00000008;

    let current_exe =
        env::current_exe().map_err(|e| format!("Cannot resolve current executable path: {}", e))?;
    let pid = std::process::id();
    let dir = updates_dir(db_path);
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create updates folder: {}", e))?;
    let bat_path = dir.join("apply-update.bat");

    let cur_str = current_exe.to_string_lossy().replace('"', "");
    let new_str = downloaded_exe.to_string_lossy().replace('"', "");
    let bak_str = format!("{}.bak", cur_str);

    // Pure ASCII batch script for Windows 7 SP1 cmd.exe
    let script = format!(
        "@echo off\r\n\
         setlocal\r\n\
         set COUNT=0\r\n\
         :waitloop\r\n\
         tasklist /FI \"PID eq {pid}\" 2>nul | find \"{pid}\" >nul\r\n\
         if not errorlevel 1 (\r\n\
             set /A COUNT+=1\r\n\
             if %COUNT% GEQ 30 goto doapply\r\n\
             ping 127.0.0.1 -n 2 >nul\r\n\
             goto waitloop\r\n\
         )\r\n\
         :doapply\r\n\
         copy /Y \"{cur}\" \"{bak}\" >nul 2>&1\r\n\
         copy /Y \"{new}\" \"{cur}\" >nul 2>&1\r\n\
         if errorlevel 1 (\r\n\
             ping 127.0.0.1 -n 3 >nul\r\n\
             copy /Y \"{new}\" \"{cur}\" >nul 2>&1\r\n\
         )\r\n\
         del /Q \"{new}\" >nul 2>&1\r\n\
         start \"\" \"{cur}\"\r\n\
         del /Q \"%~f0\" >nul 2>&1\r\n",
        pid = pid,
        cur = cur_str,
        bak = bak_str,
        new = new_str
    );

    fs::write(&bat_path, script).map_err(|e| format!("Failed to write updater script: {}", e))?;
    Command::new("cmd")
        .args(["/C", &bat_path.to_string_lossy()])
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .map_err(|e| format!("Failed to launch updater script: {}", e))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn spawn_windows_self_update(_downloaded_exe: &Path, _db_path: &str) -> Result<(), String> {
    Err("Automatic in-place restart is supported on Windows builds only.".to_string())
}

#[cfg(target_os = "windows")]
pub fn open_release_url(url: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    if !is_safe_release_url(url) {
        return Err("Refused to open non-GitHub URL.".to_string());
    }
    Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to open browser: {}", e))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn open_release_url(url: &str) -> Result<(), String> {
    if !is_safe_release_url(url) {
        return Err("Refused to open non-GitHub URL.".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn semver_parsing_and_comparison() {
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3, true)));
        assert_eq!(parse_semver("1.2.3"), Some((1, 2, 3, true)));
        assert_eq!(parse_semver("v2.0.0-beta.1"), Some((2, 0, 0, false)));
        assert_eq!(parse_semver("invalid"), None);
        assert!(is_newer_version("1.0.0", "v1.0.1"));
        assert!(is_newer_version("1.0.0", "1.1.0"));
        assert!(is_newer_version("1.9.9", "2.0.0"));
        assert!(is_newer_version("1.0.1-beta.1", "1.0.1"));
        assert!(!is_newer_version("1.0.1", "v1.0.1"));
        assert!(!is_newer_version("1.2.0", "v1.1.9"));
        assert!(!is_newer_version("1.0.0", "v1.0.0-rc.1"));
    }

    #[test]
    fn asset_picker_matches_edition_and_arch() {
        let assets = vec![
            json!({"name": "TilvoSmartBills.exe", "size": 100, "browser_download_url": "https://github.com/a/b/r/1", "url": "https://api.github.com/a/1"}),
            json!({"name": "TilvoSmartBills-x86.exe", "size": 101, "browser_download_url": "https://github.com/a/b/r/2", "url": "https://api.github.com/a/2"}),
            json!({"name": "TilvoSmartBills-Demo.exe", "size": 102, "browser_download_url": "https://github.com/a/b/r/3", "url": "https://api.github.com/a/3"}),
            json!({"name": "TilvoSmartBills-Demo-x86.exe", "size": 103, "browser_download_url": "https://github.com/a/b/r/4", "url": "https://api.github.com/a/4"}),
        ];
        assert_eq!(pick_release_asset(&assets, false, "x64").unwrap().name, "TilvoSmartBills.exe");
        assert_eq!(pick_release_asset(&assets, false, "x86").unwrap().name, "TilvoSmartBills-x86.exe");
        assert_eq!(pick_release_asset(&assets, true, "x64").unwrap().name, "TilvoSmartBills-Demo.exe");
        assert_eq!(pick_release_asset(&assets, true, "x86").unwrap().name, "TilvoSmartBills-Demo-x86.exe");
    }

    #[test]
    fn url_validation_restricts_to_github() {
        assert!(is_safe_release_url("https://github.com/hariprasath-jd/tilvo-smart-bills/releases/tag/v1.0.1"));
        assert!(is_safe_release_url("https://api.github.com/repos/hariprasath-jd/tilvo-smart-bills/releases/assets/1"));
        assert!(!is_safe_release_url("https://evil.example.com/payload.exe"));
        assert!(!is_safe_release_url("http://github.com/a/b"));
        assert!(!is_safe_release_url("javascript:alert(1)"));
    }
}
