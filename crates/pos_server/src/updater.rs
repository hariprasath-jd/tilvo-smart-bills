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
    pub digest: Option<String>,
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

/// Parses a version tag like "v1.2.3" or "1.2.3-beta.1" into (major, minor, patch, prerelease).
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64, Option<String>)> {
    let s = raw.trim().trim_start_matches('v').trim_start_matches('V');
    if s.is_empty() {
        return None;
    }
    let no_build = s.split('+').next().unwrap_or(s);
    let (core, pre) = match no_build.split_once('-') {
        Some((c, p)) => (c, Some(p.to_string())),
        None => (no_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre))
}

fn compare_prerelease(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ia = a.split('.');
    let mut ib = b.split('.');
    loop {
        match (ia.next(), ib.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(pa), Some(pb)) => {
                if pa == pb {
                    continue;
                }
                match (pa.parse::<u64>(), pb.parse::<u64>()) {
                    (Ok(na), Ok(nb)) => return na.cmp(&nb),
                    (Ok(_), Err(_)) => return std::cmp::Ordering::Less,
                    (Err(_), Ok(_)) => return std::cmp::Ordering::Greater,
                    (Err(_), Err(_)) => return pa.cmp(pb),
                }
            }
        }
    }
}

pub fn normalize_version(raw: &str) -> String {
    match parse_semver(raw) {
        Some((maj, min, pat, None)) => format!("{}.{}.{}", maj, min, pat),
        Some((_, _, _, Some(_))) => raw
            .trim()
            .trim_start_matches('v')
            .trim_start_matches('V')
            .to_string(),
        None => raw.trim().to_string(),
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let Some((cmaj, cmin, cpat, cpre)) = parse_semver(current) else {
        return false;
    };
    let Some((nmaj, nmin, npat, npre)) = parse_semver(candidate) else {
        return false;
    };
    if (nmaj, nmin, npat) != (cmaj, cmin, cpat) {
        return (nmaj, nmin, npat) > (cmaj, cmin, cpat);
    }
    match (&cpre, &npre) {
        (Some(_), None) => true,
        (None, Some(_)) | (None, None) => false,
        (Some(a), Some(b)) => compare_prerelease(b, a) == std::cmp::Ordering::Greater,
    }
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
                let digest = a
                    .get("digest")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let is_exe = name.to_ascii_lowercase().ends_with(".exe");
                return Some(ReleaseAsset {
                    name: name.to_string(),
                    size,
                    browser_download_url,
                    api_url,
                    is_exe,
                    digest,
                });
            }
        }
    }
    None
}

pub fn is_safe_release_url(url: &str) -> bool {
    let u = url.trim();
    if u.is_empty() || u.len() > 2048 || !u.is_ascii() {
        return false;
    }
    // Block control chars, whitespace, and Windows cmd.exe metacharacters
    if u.bytes().any(|b| {
        b <= 0x20
            || b == 0x7f
            || matches!(b, b'"' | b'\'' | b'&' | b'|' | b'^' | b'%' | b'<' | b'>' | b'`' | b';' | b'(' | b')' | b'\\')
    }) {
        return false;
    }
    if u.starts_with("https://github.com/")
        || u.starts_with("https://api.github.com/")
        || u.starts_with("https://objects.githubusercontent.com/")
    {
        return true;
    }
    #[cfg(any(debug_assertions, test))]
    if let Ok(base) = env::var("POS_GITHUB_API_BASE") {
        let trimmed = base.trim().trim_end_matches('/');
        if trimmed.starts_with("http://127.0.0.1:")
            && (u == trimmed || u.starts_with(&format!("{}/", trimmed)))
        {
            return true;
        }
    }
    false
}

fn github_api_base() -> String {
    #[cfg(any(debug_assertions, test))]
    if let Ok(s) = env::var("POS_GITHUB_API_BASE") {
        let trimmed = s.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "https://api.github.com".to_string()
}

pub fn check_latest_release(repo: &str, token: &str) -> Result<ReleaseInfo, String> {
    let clean_repo = repo.trim().trim_matches('/');
    if clean_repo.is_empty() || !clean_repo.contains('/') {
        return Err("Invalid update source configuration.".to_string());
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
            "Could not reach update server (offline or blocked): {}",
            e.to_string().chars().take(120).collect::<String>()
        )
    })?;

    match resp.status_code {
        200 => {}
        404 => {
            return Err("No updates published yet.".to_string());
        }
        401 => {
            return Err("Update server rejected authorization (HTTP 401).".to_string());
        }
        403 => {
            return Err("Update check temporarily unavailable (HTTP 403).".to_string());
        }
        code => {
            return Err(format!("Update server returned unexpected status HTTP {}.", code));
        }
    }

    let text = resp
        .as_str()
        .map_err(|_| "Invalid UTF-8 response from update server.".to_string())?;
    let val: Value =
        serde_json::from_str(text).map_err(|_| "Invalid JSON response from update server.".to_string())?;

    let tag_name = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if tag_name.is_empty() || parse_semver(&tag_name).is_none() {
        return Err("Latest release does not have a valid semantic version tag (e.g. v1.0.1).".to_string());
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
) -> Result<(PathBuf, usize, u128), String> {
    let started = std::time::Instant::now();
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

    use std::io::{Read, Write};
    const MAX_UPDATE_BYTES: u64 = 100 * 1024 * 1024;
    let expected_hex = match asset.digest.as_deref() {
        Some(raw) => match raw.trim().strip_prefix("sha256:") {
            Some(h) if h.trim().len() == 64 && h.trim().bytes().all(|b| b.is_ascii_hexdigit()) => {
                h.trim().to_ascii_lowercase()
            }
            _ => {
                return Err(
                    "Release asset has an invalid SHA-256 digest; refusing unverified download."
                        .to_string(),
                );
            }
        },
        None => {
            return Err(
                "Release asset is missing a SHA-256 digest; refusing unverified download."
                    .to_string(),
            );
        }
    };

    let dir = updates_dir(db_path);
    fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create updates folder: {}", e))?;
    let safe_ver: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
        .collect();
    let ext = if asset.is_exe { "exe" } else { "zip" };
    let target = dir.join(format!("TilvoSmartBills-{}.{}", safe_ver, ext));
    let nonce = pos_core::security::try_random_hex(4)
        .map_err(|e| format!("RNG error preparing update file: {}", e))?;
    let part = dir.join(format!("TilvoSmartBills-{}.{}.{}.part", safe_ver, ext, nonce));

    let resp = req.send_lazy().map_err(|e| {
        format!(
            "Failed to download update: {}",
            e.to_string().chars().take(120).collect::<String>()
        )
    })?;
    if resp.status_code != 200 {
        return Err(format!("Asset download failed (HTTP {}).", resp.status_code));
    }

    let mut file = fs::File::create(&part)
        .map_err(|e| format!("Failed to create temporary update file: {}", e))?;
    let mut total_written: u64 = 0;
    let mut first_two = [0u8; 2];
    let mut buf = vec![0u8; 64 * 1024];
    let mut reader = resp;
    let read_res: Result<(), String> = (|| {
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => return Err(format!("Failed while downloading update: {}", e)),
            };
            let next_total = total_written.saturating_add(n as u64);
            if next_total > MAX_UPDATE_BYTES {
                return Err("Downloaded update file exceeds 100 MB safety limit.".to_string());
            }
            if total_written < 2 {
                let start = total_written as usize;
                let need = (2 - start).min(n);
                first_two[start..start + need].copy_from_slice(&buf[..need]);
            }
            total_written = next_total;
            file.write_all(&buf[..n])
                .map_err(|e| format!("Failed to write update file: {}", e))?;
        }
        file.sync_all()
            .map_err(|e| format!("Failed to flush update file: {}", e))
    })();
    drop(file);
    if let Err(e) = read_res {
        let _ = fs::remove_file(&part);
        return Err(e);
    }

    if total_written == 0 {
        let _ = fs::remove_file(&part);
        return Err("Downloaded update file is empty.".to_string());
    }
    if asset.size > 0 && total_written != asset.size {
        let _ = fs::remove_file(&part);
        return Err(format!(
            "Downloaded update size mismatch (expected {} bytes, got {} bytes).",
            asset.size, total_written
        ));
    }
    if asset.is_exe && (total_written < 2 || &first_two != b"MZ") {
        let _ = fs::remove_file(&part);
        return Err("Downloaded .exe failed Windows PE header check.".to_string());
    }

    let part_bytes = match fs::read(&part) {
        Ok(b) => b,
        Err(e) => {
            let _ = fs::remove_file(&part);
            return Err(format!("Failed to verify update file: {}", e));
        }
    };
    let actual_hex = pos_core::security::sha256_hex(&part_bytes);
    drop(part_bytes);
    if !pos_core::security::constant_time_eq(actual_hex.as_bytes(), expected_hex.as_bytes()) {
        let _ = fs::remove_file(&part);
        return Err("Downloaded update failed SHA-256 integrity verification.".to_string());
    }

    if let Err(e) = fs::rename(&part, &target) {
        let _ = fs::remove_file(&part);
        return Err(format!("Failed to finalize update file: {}", e));
    }

    Ok((target, total_written as usize, started.elapsed().as_millis()))
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn build_windows_update_script(
    pid: u32,
    cur_exe: &Path,
    new_exe: &Path,
    db_path: &str,
) -> String {
    let data_dir = Path::new(db_path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let log_path = data_dir.join("tilvosmartbills.log");
    let inst_path = data_dir.join(".instance");
    let cur_dir = cur_exe
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));

    // Strip characters that can break cmd.exe quoted assignments (`"` and newlines)
    // and escape `%` -> `%%` so environment variable expansion cannot trigger.
    let sanitize_bat_path = |p: &Path| -> String {
        p.to_string_lossy()
            .replace(['"', '\r', '\n'], "")
            .replace('%', "%%")
    };
    let cur_str = sanitize_bat_path(cur_exe);
    let cur_dir_str = sanitize_bat_path(&cur_dir);
    let new_str = sanitize_bat_path(new_exe);
    let bak_str = format!("{}.bak", cur_str);
    let log_str = sanitize_bat_path(&log_path);
    let inst_str = sanitize_bat_path(&inst_path);

    // Pure ASCII batch script designed for Windows 7 SP1 - Windows 11 cmd.exe.
    // Logs every step to tilvosmartbills.log, retries locked replacements up to 10 times,
    // preserves .bak until replacement succeeds, rolls back from .bak on failure, and
    // never deletes the downloaded .exe if replacement fails.
    format!(
        "@echo off\r\n\
         setlocal EnableExtensions DisableDelayedExpansion\r\n\
         set \"LOG={log}\"\r\n\
         set \"CUR={cur}\"\r\n\
         set \"CURDIR={curdir}\"\r\n\
         set \"NEW={new}\"\r\n\
         set \"BAK={bak}\"\r\n\
         set \"INST={inst}\"\r\n\
         call :log INFO \"Updater script started (old_pid={pid})\"\r\n\
         if not exist \"%NEW%\" (\r\n\
             call :log ERROR \"Downloaded update file missing\"\r\n\
             goto relaunch\r\n\
         )\r\n\
         set /A WAIT_COUNT=0\r\n\
         :waitloop\r\n\
         tasklist /FI \"PID eq {pid}\" /FO CSV /NH 2>nul | findstr /R /C:\"^\\\"[^\\\"]*\\\",\\\"{pid}\\\"\" >nul\r\n\
         if not errorlevel 1 (\r\n\
             set /A WAIT_COUNT+=1\r\n\
             if %WAIT_COUNT% EQU 1 call :log INFO \"Waiting for old process PID {pid} to exit\"\r\n\
             if %WAIT_COUNT% GEQ 30 (\r\n\
                 call :log ERROR \"Old process PID {pid} did not exit after 30 checks; aborting replacement to prevent corruption\"\r\n\
                 goto done\r\n\
             )\r\n\
             ping 127.0.0.1 -n 2 >nul\r\n\
             goto waitloop\r\n\
         )\r\n\
         call :log INFO \"Old process PID {pid} exited cleanly (checks=%WAIT_COUNT%)\"\r\n\
         ping 127.0.0.1 -n 2 >nul\r\n\
         if exist \"%INST%\" (\r\n\
             del /F /Q \"%INST%\" >nul 2>&1\r\n\
             call :log INFO \"Cleared stale .instance file\"\r\n\
         )\r\n\
         set /A TRY_COUNT=0\r\n\
         :replaceloop\r\n\
         set /A TRY_COUNT+=1\r\n\
         if not exist \"%CUR%\" if exist \"%BAK%\" (\r\n\
             move /Y \"%BAK%\" \"%CUR%\" >nul 2>&1\r\n\
             if not errorlevel 1 call :log WARN \"Restored missing executable from .bak before retry\"\r\n\
         )\r\n\
         if exist \"%CUR%\" if exist \"%BAK%\" del /F /Q \"%BAK%\" >nul 2>&1\r\n\
         move /Y \"%CUR%\" \"%BAK%\" >nul 2>&1\r\n\
         if not errorlevel 1 (\r\n\
             move /Y \"%NEW%\" \"%CUR%\" >nul 2>&1\r\n\
             if not errorlevel 1 (\r\n\
                 call :log INFO \"Replaced executable via atomic move (attempt %TRY_COUNT%)\"\r\n\
                 goto relaunch\r\n\
             )\r\n\
             call :log WARN \"Move of new exe failed after backup (attempt %TRY_COUNT%); trying copy\"\r\n\
             copy /Y \"%NEW%\" \"%CUR%\" >nul 2>&1\r\n\
             if not errorlevel 1 (\r\n\
                 del /F /Q \"%NEW%\" >nul 2>&1\r\n\
                 call :log INFO \"Replaced executable via copy (attempt %TRY_COUNT%)\"\r\n\
                 goto relaunch\r\n\
             )\r\n\
             move /Y \"%BAK%\" \"%CUR%\" >nul 2>&1\r\n\
             call :log WARN \"Rolled back old executable after failed replace (attempt %TRY_COUNT%)\"\r\n\
         ) else (\r\n\
             if exist \"%CUR%\" (\r\n\
                 copy /Y \"%CUR%\" \"%BAK%\" >nul 2>&1\r\n\
                 if not errorlevel 1 (\r\n\
                     copy /Y \"%NEW%\" \"%CUR%\" >nul 2>&1\r\n\
                     if not errorlevel 1 (\r\n\
                         del /F /Q \"%NEW%\" >nul 2>&1\r\n\
                         call :log INFO \"Replaced executable via overwrite copy (attempt %TRY_COUNT%)\"\r\n\
                         goto relaunch\r\n\
                     )\r\n\
                     copy /Y \"%BAK%\" \"%CUR%\" >nul 2>&1\r\n\
                 )\r\n\
             )\r\n\
         )\r\n\
         if %TRY_COUNT% LSS 10 (\r\n\
             call :log WARN \"Executable locked; retrying in 2s (attempt %TRY_COUNT%/10)\"\r\n\
             ping 127.0.0.1 -n 3 >nul\r\n\
             goto replaceloop\r\n\
         )\r\n\
         call :log ERROR \"Failed to replace executable after 10 attempts; keeping downloaded file and backup\"\r\n\
         :relaunch\r\n\
         if not exist \"%CUR%\" if exist \"%BAK%\" (\r\n\
             move /Y \"%BAK%\" \"%CUR%\" >nul 2>&1\r\n\
         )\r\n\
         if exist \"%CUR%\" (\r\n\
             call :log INFO \"Relaunching application with --refresh-shortcut\"\r\n\
             start \"\" /D \"%CURDIR%\" \"%CUR%\" --refresh-shortcut\r\n\
         ) else (\r\n\
             call :log ERROR \"Target executable missing at relaunch\"\r\n\
         )\r\n\
         :done\r\n\
         call :log INFO \"Updater script finished\"\r\n\
         (goto) 2>nul & del /F /Q \"%~f0\" >nul 2>&1\r\n\
         exit /b 0\r\n\
         :log\r\n\
         set \"LVL=%~1    \"\r\n\
         set \"LVL=%LVL:~0,5%\"\r\n\
         >>\"%LOG%\" echo %date% %time% ^| [%LVL%] ^| [UPDATE ] ^| %~2\r\n\
         exit /b 0\r\n",
        log = log_str,
        cur = cur_str,
        curdir = cur_dir_str,
        new = new_str,
        bak = bak_str,
        inst = inst_str,
        pid = pid,
    )
}

#[cfg(target_os = "windows")]
pub fn spawn_windows_self_update(downloaded_exe: &Path, db_path: &str) -> Result<PathBuf, String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let current_exe =
        env::current_exe().map_err(|e| format!("Cannot resolve current executable path: {}", e))?;
    let pid = std::process::id();
    let dir = updates_dir(db_path);
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create updates folder: {}", e))?;
    let bat_path = dir.join("apply-update.bat");

    let script = build_windows_update_script(pid, &current_exe, downloaded_exe, db_path);
    fs::write(&bat_path, script).map_err(|e| format!("Failed to write updater script: {}", e))?;

    // Windows cmd.exe /C requires double-wrapping quotes when the script path contains spaces.
    // Use CREATE_NO_WINDOW alone (not DETACHED_PROCESS) with nul stdio for reliable Win7/10/11 execution.
    let bat_clean = bat_path.to_string_lossy().replace(['"', '\r', '\n'], "");
    let raw = format!("/D /C \"\"{}\"\"", bat_clean);
    Command::new("cmd.exe")
        .raw_arg(raw)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to launch updater script: {}", e))?;
    Ok(bat_path)
}

#[cfg(not(target_os = "windows"))]
pub fn spawn_windows_self_update(_downloaded_exe: &Path, _db_path: &str) -> Result<PathBuf, String> {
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
    // Launch directly via rundll32 FileProtocolHandler (never through cmd.exe /C start)
    Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", url.trim()])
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

fn percent_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// Checks whether the GitHub API endpoint (or configured local test base) is reachable.
pub fn check_internet_connected() -> bool {
    let base = github_api_base();
    let probe = format!("{}/zen", base);
    match minreq::get(&probe)
        .with_header("User-Agent", format!("TilvoSmartBills/{}", APP_VERSION))
        .with_timeout(4)
        .send()
    {
        Ok(resp) => resp.status_code > 0 && resp.status_code < 600,
        Err(_) => false,
    }
}

/// Builds a safe pre-filled GitHub New Issue URL (truncated to stay URL-safe on Win7).
pub fn build_github_new_issue_url(repo: &str, title: &str, body: &str) -> String {
    let clean_repo = if repo.trim().is_empty() {
        "hariprasath-jd/tilvo-smart-bills"
    } else {
        repo.trim().trim_matches('/')
    };
    let short_title: String = title.trim().chars().take(120).collect();
    let short_body: String = body.trim().chars().take(1200).collect();
    format!(
        "https://github.com/{}/issues/new?title={}&body={}",
        clean_repo,
        percent_encode_component(&short_title),
        percent_encode_component(&short_body)
    )
}

/// Outcome of attempting to submit an unhandled exception report to GitHub Issues.
pub enum IssueSubmitOutcome {
    /// Successfully created a GitHub issue via REST API; holds html_url.
    Sent(String),
    /// Online, but no API token is configured; holds pre-filled browser new-issue URL.
    NeedsManualBrowser(String),
    /// Offline (cannot reach GitHub API); caller should keep in DB queue and retry later.
    Offline(String),
    /// Reachable API returned an error; caller can keep in DB queue and retry later.
    Failed(String),
}

pub fn submit_github_issue(
    repo: &str,
    token: &str,
    title: &str,
    body: &str,
) -> IssueSubmitOutcome {
    if !check_internet_connected() {
        return IssueSubmitOutcome::Offline(
            "No internet connection detected. Saved in local queue for automatic retry.".to_string(),
        );
    }
    let clean_repo = if repo.trim().is_empty() {
        "hariprasath-jd/tilvo-smart-bills"
    } else {
        repo.trim().trim_matches('/')
    };
    let eff_token = if !token.trim().is_empty() {
        token.trim().to_string()
    } else {
        env::var("POS_GITHUB_ISSUE_TOKEN").unwrap_or_default().trim().to_string()
    };
    if eff_token.is_empty() {
        let manual_url = build_github_new_issue_url(clean_repo, title, body);
        return IssueSubmitOutcome::NeedsManualBrowser(manual_url);
    }

    let url = format!("{}/repos/{}/issues", github_api_base(), clean_repo);
    let payload = serde_json::json!({
        "title": title.chars().take(180).collect::<String>(),
        "body": body.chars().take(18000).collect::<String>(),
        "labels": ["bug", "auto-report"]
    });
    let body_bytes = match serde_json::to_vec(&payload) {
        Ok(b) => b,
        Err(e) => return IssueSubmitOutcome::Failed(format!("JSON encode error: {}", e)),
    };
    let resp = minreq::post(&url)
        .with_header("User-Agent", format!("TilvoSmartBills/{}", APP_VERSION))
        .with_header("Accept", "application/vnd.github+json")
        .with_header("Content-Type", "application/json")
        .with_header("Authorization", format!("Bearer {}", eff_token))
        .with_timeout(12)
        .with_body(body_bytes)
        .send();

    match resp {
        Ok(r) if r.status_code == 200 || r.status_code == 201 => {
            let parsed = serde_json::from_slice::<Value>(r.as_bytes()).unwrap_or(Value::Null);
            let html_url = parsed
                .get("html_url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            IssueSubmitOutcome::Sent(html_url)
        }
        Ok(r) => {
            let msg = r.as_str().unwrap_or("").chars().take(240).collect::<String>();
            IssueSubmitOutcome::Failed(format!("GitHub API HTTP {}: {}", r.status_code, msg))
        }
        Err(e) => IssueSubmitOutcome::Offline(format!("Network error: {}", e)),
    }
}

pub fn is_safe_github_issue_url(url: &str) -> bool {
    let u = url.trim();
    if !u.starts_with("https://github.com/")
        || u.len() > 4096
        || !u.is_ascii()
        || u.bytes().any(|b| {
            b <= 0x20 || b == 0x7f || matches!(b, b'"' | b'\'' | b'<' | b'>' | b'`' | b'\\')
        })
    {
        return false;
    }
    let path_part = u.split(['?', '#']).next().unwrap_or(u);
    let segments: Vec<&str> = path_part
        .trim_start_matches("https://github.com/")
        .split('/')
        .collect();
    // Require https://github.com/<owner>/<repo>/issues/new or /issues/<num>
    if segments.len() != 4 || segments[0].is_empty() || segments[1].is_empty() || segments[2] != "issues" {
        return false;
    }
    segments[3] == "new" || (!segments[3].is_empty() && segments[3].bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(target_os = "windows")]
pub fn open_github_issue_url(url: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let u = url.trim();
    if !is_safe_github_issue_url(u) {
        return Err("Refused to open non-GitHub issue URL.".to_string());
    }
    Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", u])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("Failed to open browser: {}", e))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn open_github_issue_url(url: &str) -> Result<(), String> {
    let u = url.trim();
    if !is_safe_github_issue_url(u) {
        return Err("Refused to open non-GitHub issue URL.".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn semver_parsing_and_comparison() {
        assert_eq!(parse_semver("v1.2.3"), Some((1, 2, 3, None)));
        assert_eq!(parse_semver("1.2.3"), Some((1, 2, 3, None)));
        assert_eq!(parse_semver("v2.0.0-beta.1"), Some((2, 0, 0, Some("beta.1".to_string()))));
        assert_eq!(parse_semver("invalid"), None);
        assert!(is_newer_version("1.0.0", "v1.0.1"));
        assert!(is_newer_version("1.0.0", "1.1.0"));
        assert!(is_newer_version("1.9.9", "2.0.0"));
        assert!(is_newer_version("1.0.1-beta.1", "1.0.1"));
        assert!(is_newer_version("1.0.1-alpha.1", "1.0.1-beta.1"));
        assert!(is_newer_version("1.0.1-beta.2", "1.0.1-beta.10"));
        assert!(!is_newer_version("1.0.1-beta.1", "1.0.1-alpha.9"));
        assert!(!is_newer_version("1.0.1", "v1.0.1"));
        assert!(!is_newer_version("1.2.0", "v1.1.9"));
        assert!(!is_newer_version("1.0.0", "v1.0.0-rc.1"));
    }

    #[test]
    fn asset_picker_matches_edition_and_arch() {
        let assets = vec![
            json!({"name": "TilvoSmartBills.exe", "size": 100, "browser_download_url": "https://github.com/a/b/r/1", "url": "https://api.github.com/a/1", "digest": "sha256:abcd"}),
            json!({"name": "TilvoSmartBills-x86.exe", "size": 101, "browser_download_url": "https://github.com/a/b/r/2", "url": "https://api.github.com/a/2"}),
            json!({"name": "TilvoSmartBills-Demo.exe", "size": 102, "browser_download_url": "https://github.com/a/b/r/3", "url": "https://api.github.com/a/3"}),
            json!({"name": "TilvoSmartBills-Demo-x86.exe", "size": 103, "browser_download_url": "https://github.com/a/b/r/4", "url": "https://api.github.com/a/4"}),
        ];
        let x64 = pick_release_asset(&assets, false, "x64").unwrap();
        assert_eq!(x64.name, "TilvoSmartBills.exe");
        assert_eq!(x64.digest.as_deref(), Some("sha256:abcd"));
        assert_eq!(pick_release_asset(&assets, false, "x86").unwrap().name, "TilvoSmartBills-x86.exe");
        assert_eq!(pick_release_asset(&assets, true, "x64").unwrap().name, "TilvoSmartBills-Demo.exe");
        assert_eq!(pick_release_asset(&assets, true, "x86").unwrap().name, "TilvoSmartBills-Demo-x86.exe");
    }

    #[test]
    fn url_validation_restricts_to_github() {
        assert!(is_safe_release_url("https://github.com/hariprasath-jd/tilvo-smart-bills/releases/tag/v1.0.1"));
        assert!(is_safe_release_url("https://api.github.com/repos/hariprasath-jd/tilvo-smart-bills/releases/assets/1"));
        assert!(is_safe_release_url("https://objects.githubusercontent.com/github-production-release-asset/1"));
        assert!(!is_safe_release_url("https://evil.example.com/payload.exe"));
        assert!(!is_safe_release_url("http://github.com/a/b"));
        assert!(!is_safe_release_url("javascript:alert(1)"));
        assert!(!is_safe_release_url("https://github.com/a/b&calc.exe"));
        assert!(!is_safe_release_url("https://github.com/a/b|whoami"));
        assert!(!is_safe_release_url("https://github.com/a/b%COMSPEC%"));
        assert!(!is_safe_release_url("https://github.com/a/b\"calc"));
    }

    #[test]
    fn windows_update_script_includes_logging_retries_and_rollback() {
        let s = build_windows_update_script(
            4242,
            Path::new(r"C:\Users\Shop %Owner%\Desktop\TilvoSmartBills.exe"),
            Path::new(r"C:\Users\Shop Owner\AppData\Local\TilvoSmartBills\updates\TilvoSmartBills-1.0.2.exe"),
            r"C:\Users\Shop Owner\AppData\Local\TilvoSmartBills\retail_pos.db.enc",
        );
        assert!(s.is_ascii());
        assert!(s.contains("DisableDelayedExpansion"));
        assert!(s.contains("%%Owner%%"));
        assert!(s.contains("old_pid=4242"));
        assert!(s.contains(r#"tasklist /FI "PID eq 4242" /FO CSV /NH 2>nul | findstr /R /C:"^\"[^\"]*\",\"4242\"" >nul"#));
        assert!(s.contains("tilvosmartbills.log"));
        assert!(s.contains(".instance"));
        assert!(s.contains("--refresh-shortcut"));
        assert!(s.contains("aborting replacement to prevent corruption"));
        assert!(s.contains("Restored missing executable from .bak before retry"));
        assert!(s.contains("Rolled back old executable"));
        assert!(s.contains("keeping downloaded file and backup"));
        assert!(s.contains("call :log INFO"));
        assert!(s.contains("call :log WARN"));
        assert!(s.contains("call :log ERROR"));
    }

    #[test]
    fn issue_url_validation_requires_issues_new_or_number() {
        assert!(is_safe_github_issue_url(
            "https://github.com/hariprasath-jd/tilvo-smart-bills/issues/new?title=Bug&body=Details"
        ));
        assert!(is_safe_github_issue_url(
            "https://github.com/hariprasath-jd/tilvo-smart-bills/issues/42"
        ));
        assert!(!is_safe_github_issue_url("https://github.com/hariprasath-jd/tilvo-smart-bills"));
        assert!(!is_safe_github_issue_url("https://github.com/hariprasath-jd/tilvo-smart-bills/releases"));
        assert!(!is_safe_github_issue_url("https://github.com/a/b/issues/abc"));
        assert!(!is_safe_github_issue_url("https://evil.example.com/a/b/issues/new"));
    }

    #[test]
    fn download_fails_closed_without_valid_sha256_digest() {
        let asset_no_digest = ReleaseAsset {
            name: "TilvoSmartBills.exe".to_string(),
            size: 100,
            browser_download_url: "https://github.com/hariprasath-jd/tilvo-smart-bills/releases/download/v1.0.7/TilvoSmartBills.exe".to_string(),
            api_url: String::new(),
            is_exe: true,
            digest: None,
        };
        let err = download_release_asset(&asset_no_digest, "1.0.7", "", ":memory:")
            .expect_err("missing digest must fail closed");
        assert!(err.contains("missing a SHA-256 digest"));

        let mut asset_bad_digest = asset_no_digest;
        asset_bad_digest.digest = Some("sha256:not-hex".to_string());
        let err2 = download_release_asset(&asset_bad_digest, "1.0.7", "", ":memory:")
            .expect_err("invalid digest must fail closed");
        assert!(err2.contains("invalid SHA-256 digest"));
    }
}
