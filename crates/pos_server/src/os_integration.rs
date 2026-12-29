use std::env;
use std::fs;
use std::path::{Path, PathBuf};

const REGISTRATION_SCHEMA: &str = "v2-desktop+menu";

pub fn app_display_name() -> &'static str {
    if cfg!(feature = "demo") {
        "Tilvo Smart Bills Demo"
    } else {
        "Tilvo Smart Bills"
    }
}

pub fn app_description() -> &'static str {
    if cfg!(feature = "demo") {
        "Tilvo Smart Bills Demo - Sample Offline GST Retail POS"
    } else {
        "Tilvo Smart Bills - Offline GST Retail POS"
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn canonical_exe_name() -> &'static str {
    if cfg!(feature = "demo") {
        "TilvoSmartBills-Demo.exe"
    } else {
        "TilvoSmartBills.exe"
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn windows_shortcut_filename() -> String {
    format!("{}.lnk", app_display_name())
}

fn marker_path(db_path: &str) -> PathBuf {
    Path::new(db_path)
        .parent()
        .map(|p| p.join(".os_registered"))
        .unwrap_or_else(|| PathBuf::from(".os_registered"))
}

fn marker_prefix(exe_path: &Path, version: &str, display_name: &str) -> String {
    format!(
        "{}|{}|{}|{}",
        REGISTRATION_SCHEMA,
        exe_path.to_string_lossy(),
        version,
        display_name
    )
}

fn marker_payload_with_targets(
    exe_path: &Path,
    version: &str,
    display_name: &str,
    desktop_path: &str,
    menu_path: &str,
) -> String {
    format!(
        "{}\nDESKTOP={}\nMENU={}\n",
        marker_prefix(exe_path, version, display_name),
        desktop_path,
        menu_path
    )
}

fn parse_marker(content: &str) -> Option<(String, Option<String>, Option<String>)> {
    let mut lines = content.lines();
    let header = lines.next()?.trim().to_string();
    let mut desktop = None;
    let mut menu = None;
    for line in lines {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("DESKTOP=") {
            if !v.is_empty() {
                desktop = Some(v.to_string());
            }
        } else if let Some(v) = trimmed.strip_prefix("MENU=") {
            if !v.is_empty() {
                menu = Some(v.to_string());
            }
        }
    }
    Some((header, desktop, menu))
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn format_windows_shortcuts_vbs() -> &'static str {
    // Uses WScript.Shell SpecialFolders so Desktop (including OneDrive redirection on
    // Win10/11) and Start Menu -> Programs resolve natively on Win7, Win8, Win10, and Win11.
    // All paths are passed via WScript.Arguments to avoid quoting/escaping bugs.
    "\
Option Explicit\r\n\
Dim sh, fso, exePath, workDir, desc, iconLoc, lnkName, fbDesk, fbMenu, outPath\r\n\
Dim deskDir, menuDir, deskLnk, menuLnk, lines\r\n\
Set sh = CreateObject(\"WScript.Shell\")\r\n\
Set fso = CreateObject(\"Scripting.FileSystemObject\")\r\n\
exePath = WScript.Arguments(0)\r\n\
workDir = WScript.Arguments(1)\r\n\
desc = WScript.Arguments(2)\r\n\
iconLoc = WScript.Arguments(3)\r\n\
lnkName = WScript.Arguments(4)\r\n\
fbDesk = WScript.Arguments(5)\r\n\
fbMenu = WScript.Arguments(6)\r\n\
outPath = WScript.Arguments(7)\r\n\
\r\n\
deskDir = \"\"\r\n\
menuDir = \"\"\r\n\
On Error Resume Next\r\n\
deskDir = sh.SpecialFolders(\"Desktop\")\r\n\
Err.Clear\r\n\
menuDir = sh.SpecialFolders(\"Programs\")\r\n\
Err.Clear\r\n\
On Error GoTo 0\r\n\
\r\n\
If Len(Trim(deskDir)) = 0 Or Not fso.FolderExists(deskDir) Then\r\n\
  If Len(Trim(fbDesk)) > 0 Then deskDir = fbDesk\r\n\
End If\r\n\
If Len(Trim(menuDir)) = 0 Or Not fso.FolderExists(menuDir) Then\r\n\
  If Len(Trim(fbMenu)) > 0 Then menuDir = fbMenu\r\n\
End If\r\n\
\r\n\
lines = \"\"\r\n\
If Len(Trim(deskDir)) > 0 Then\r\n\
  EnsureFolder deskDir\r\n\
  deskLnk = fso.BuildPath(deskDir, lnkName)\r\n\
  lines = lines & SaveShortcut(deskLnk, \"DESKTOP\") & vbCrLf\r\n\
Else\r\n\
  lines = lines & \"DESKTOP_ERR=Desktop folder could not be resolved\" & vbCrLf\r\n\
End If\r\n\
\r\n\
If Len(Trim(menuDir)) > 0 Then\r\n\
  EnsureFolder menuDir\r\n\
  menuLnk = fso.BuildPath(menuDir, lnkName)\r\n\
  lines = lines & SaveShortcut(menuLnk, \"MENU\") & vbCrLf\r\n\
Else\r\n\
  lines = lines & \"MENU_ERR=Start Menu Programs folder could not be resolved\" & vbCrLf\r\n\
End If\r\n\
\r\n\
WriteOut outPath, lines\r\n\
\r\n\
Sub EnsureFolder(folderPath)\r\n\
  On Error Resume Next\r\n\
  If Not fso.FolderExists(folderPath) Then\r\n\
    Dim parent\r\n\
    parent = fso.GetParentFolderName(folderPath)\r\n\
    If Len(parent) > 0 And Not fso.FolderExists(parent) Then EnsureFolder parent\r\n\
    fso.CreateFolder folderPath\r\n\
  End If\r\n\
  Err.Clear\r\n\
  On Error GoTo 0\r\n\
End Sub\r\n\
\r\n\
Function SaveShortcut(lnkPath, label)\r\n\
  On Error Resume Next\r\n\
  Dim lnk\r\n\
  Set lnk = sh.CreateShortcut(lnkPath)\r\n\
  lnk.TargetPath = exePath\r\n\
  lnk.WorkingDirectory = workDir\r\n\
  lnk.Description = desc\r\n\
  lnk.IconLocation = iconLoc\r\n\
  lnk.WindowStyle = 1\r\n\
  lnk.Save\r\n\
  If Err.Number = 0 Then\r\n\
    SaveShortcut = label & \"_OK=\" & lnkPath\r\n\
  Else\r\n\
    SaveShortcut = label & \"_ERR=\" & Err.Description\r\n\
    Err.Clear\r\n\
  End If\r\n\
  On Error GoTo 0\r\n\
End Function\r\n\
\r\n\
Sub WriteOut(path, text)\r\n\
  On Error Resume Next\r\n\
  Dim stm\r\n\
  Set stm = CreateObject(\"ADODB.Stream\")\r\n\
  If Err.Number = 0 Then\r\n\
    stm.Type = 2\r\n\
    stm.Charset = \"utf-8\"\r\n\
    stm.Open\r\n\
    stm.WriteText text\r\n\
    stm.SaveToFile path, 2\r\n\
    Dim saveErr\r\n\
    saveErr = Err.Number\r\n\
    stm.Close\r\n\
    If saveErr = 0 Then\r\n\
      On Error GoTo 0\r\n\
      Exit Sub\r\n\
    End If\r\n\
  End If\r\n\
  Err.Clear\r\n\
  Dim f\r\n\
  Set f = fso.CreateTextFile(path, True, False)\r\n\
  If Err.Number = 0 Then\r\n\
    f.Write text\r\n\
    f.Close\r\n\
  End If\r\n\
  Err.Clear\r\n\
  On Error GoTo 0\r\n\
End Sub\r\n"
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Default, PartialEq, Eq)]
struct ShortcutReport {
    desktop_ok: Option<String>,
    desktop_err: Option<String>,
    menu_ok: Option<String>,
    menu_err: Option<String>,
}

#[cfg_attr(not(windows), allow(dead_code))]
fn parse_shortcut_report(raw: &str) -> ShortcutReport {
    let cleaned = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut rep = ShortcutReport::default();
    for line in cleaned.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("DESKTOP_OK=") {
            rep.desktop_ok = Some(v.to_string());
        } else if let Some(v) = trimmed.strip_prefix("DESKTOP_ERR=") {
            rep.desktop_err = Some(v.to_string());
        } else if let Some(v) = trimmed.strip_prefix("MENU_OK=") {
            rep.menu_ok = Some(v.to_string());
        } else if let Some(v) = trimmed.strip_prefix("MENU_ERR=") {
            rep.menu_err = Some(v.to_string());
        }
    }
    rep
}

#[cfg(target_os = "windows")]
fn fallback_start_menu_programs_dir() -> String {
    if let Ok(appdata) = env::var("APPDATA") {
        let trimmed = appdata.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .to_string_lossy()
                .to_string();
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        let trimmed = profile.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed)
                .join("AppData")
                .join("Roaming")
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .to_string_lossy()
                .to_string();
        }
    }
    String::new()
}

#[cfg(target_os = "windows")]
fn fallback_desktop_dir() -> String {
    if let Ok(profile) = env::var("USERPROFILE") {
        let trimmed = profile.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed)
                .join("Desktop")
                .to_string_lossy()
                .to_string();
        }
    }
    String::new()
}

#[cfg(target_os = "windows")]
fn create_windows_shortcuts(
    exe_path: &Path,
    work_dir: &Path,
    description: &str,
    lnk_name: &str,
    db_path: &str,
) -> Result<ShortcutReport, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let script_dir = Path::new(db_path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(env::temp_dir);
    let _ = fs::create_dir_all(&script_dir);
    let nonce = pos_core::security::random_hex(4);
    let pid = std::process::id();
    let vbs_path = script_dir.join(format!("register-shortcut-{}-{}.vbs", pid, nonce));
    let out_path = script_dir.join(format!("register-shortcut-{}-{}.out", pid, nonce));
    let _ = fs::remove_file(&out_path);

    fs::write(&vbs_path, format_windows_shortcuts_vbs())
        .map_err(|e| format!("Failed to write shortcut script: {}", e))?;

    let icon_loc = format!("{},0", exe_path.to_string_lossy());
    let fb_desk = fallback_desktop_dir();
    let fb_menu = fallback_start_menu_programs_dir();
    let output = Command::new("wscript.exe")
        .args([
            "//B",
            "//Nologo",
            &vbs_path.to_string_lossy(),
            &exe_path.to_string_lossy(),
            &work_dir.to_string_lossy(),
            description,
            &icon_loc,
            lnk_name,
            &fb_desk,
            &fb_menu,
            &out_path.to_string_lossy(),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let report_raw = fs::read(&out_path).ok();
    let _ = fs::remove_file(&vbs_path);
    let _ = fs::remove_file(&out_path);

    let out = output.map_err(|e| format!("Failed to run wscript.exe: {}", e))?;
    if !out.status.success() {
        return Err(format!("wscript.exe exited with status {}", out.status));
    }

    let report = report_raw
        .map(|bytes| parse_shortcut_report(&String::from_utf8_lossy(&bytes)))
        .unwrap_or_default();

    if report.desktop_ok.is_none() && report.menu_ok.is_none() {
        let details = format!(
            "desktop={:?}, menu={:?}",
            report.desktop_err, report.menu_err
        );
        return Err(format!("Failed to create Windows shortcuts ({})", details));
    }

    Ok(report)
}

#[cfg(target_os = "windows")]
fn register_app_paths_key(exe_key_name: &str, exe_path: &Path, exe_dir: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let reg_key = format!(
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\App Paths\{}",
        exe_key_name
    );
    let exe_str = exe_path.to_string_lossy().to_string();
    // Avoid trailing backslash escaping the closing quote in reg.exe (e.g. C:\)
    let dir_str = exe_dir.to_string_lossy().trim_end_matches('\\').to_string();

    let st1 = Command::new("reg.exe")
        .args(["add", &reg_key, "/ve", "/d", &exe_str, "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("Failed to run reg.exe: {}", e))?;
    if !st1.success() {
        return Err(format!("reg.exe default value failed with {}", st1));
    }

    let st2 = Command::new("reg.exe")
        .args(["add", &reg_key, "/v", "Path", "/d", &dir_str, "/f"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map_err(|e| format!("Failed to run reg.exe: {}", e))?;
    if !st2.success() {
        return Err(format!("reg.exe Path value failed with {}", st2));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub fn ensure_os_app_registration(db_path: &str, version: &str, force: bool) -> Result<Option<String>, String> {
    let exe_path = env::current_exe().map_err(|e| format!("Cannot resolve current exe: {}", e))?;
    let exe_dir = exe_path
        .parent()
        .ok_or_else(|| "Cannot resolve executable directory".to_string())?;

    let display = app_display_name();
    let expected_prefix = marker_prefix(&exe_path, version, display);
    let marker = marker_path(db_path);

    if !force {
        if let Ok(existing) = fs::read_to_string(&marker) {
            if let Some((hdr, desk, menu)) = parse_marker(&existing) {
                if hdr == expected_prefix {
                    let desk_done = desk.as_deref().map(|p| p == "SKIPPED" || Path::new(p).is_file()).unwrap_or(false);
                    let menu_done = menu.as_deref().map(|p| p == "SKIPPED" || Path::new(p).is_file()).unwrap_or(false);
                    if desk_done && menu_done {
                        return Ok(None);
                    }
                }
            }
        }
    }

    let lnk_name = windows_shortcut_filename();
    let report = create_windows_shortcuts(&exe_path, exe_dir, app_description(), &lnk_name, db_path)?;

    let mut reg_notes = Vec::new();
    let canonical = canonical_exe_name();
    if let Err(e) = register_app_paths_key(canonical, &exe_path, exe_dir) {
        reg_notes.push(format!("App Paths ({}) FAILED: {}", canonical, e));
    }
    if let Some(actual_name) = exe_path.file_name().and_then(|s| s.to_str()) {
        if !actual_name.eq_ignore_ascii_case(canonical)
            && actual_name.to_ascii_lowercase().ends_with(".exe")
        {
            if let Err(e) = register_app_paths_key(actual_name, &exe_path, exe_dir) {
                reg_notes.push(format!("App Paths ({}) FAILED: {}", actual_name, e));
            }
        }
    }

    let desk_str = report
        .desktop_ok
        .clone()
        .unwrap_or_else(|| "SKIPPED".to_string());
    let menu_str = report
        .menu_ok
        .clone()
        .unwrap_or_else(|| "SKIPPED".to_string());
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let payload = marker_payload_with_targets(&exe_path, version, display, &desk_str, &menu_str);
    let _ = fs::write(&marker, &payload);

    let mut notes = Vec::new();
    if let Some(p) = &report.desktop_ok {
        notes.push(format!("Desktop: {}", p));
    } else if let Some(e) = &report.desktop_err {
        notes.push(format!("Desktop FAILED: {}", e));
    }
    if let Some(p) = &report.menu_ok {
        notes.push(format!("Start Menu: {}", p));
    } else if let Some(e) = &report.menu_err {
        notes.push(format!("Start Menu FAILED: {}", e));
    }
    notes.extend(reg_notes);

    Ok(Some(format!(
        "Registered OS shortcuts ({}) -> {}",
        notes.join(" | "),
        exe_path.display()
    )))
}

#[cfg(not(target_os = "windows"))]
fn desktop_file_name() -> &'static str {
    if cfg!(feature = "demo") {
        "tilvo-smart-bills-demo.desktop"
    } else {
        "tilvo-smart-bills.desktop"
    }
}

#[cfg(not(target_os = "windows"))]
fn applications_entry_path() -> Option<PathBuf> {
    let base = env::var("XDG_DATA_HOME")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var("HOME")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join(".local").join("share"))
        })?;
    Some(base.join("applications").join(desktop_file_name()))
}

#[cfg(not(target_os = "windows"))]
fn linux_desktop_shortcut_path() -> Option<PathBuf> {
    let desk_dir = env::var("XDG_DESKTOP_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env::var("HOME")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join("Desktop"))
        })?;
    if desk_dir.is_dir() {
        Some(desk_dir.join(desktop_file_name()))
    } else {
        None
    }
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn format_desktop_entry(exe_path: &Path, display_name: &str, description: &str) -> String {
    let raw = exe_path
        .to_string_lossy()
        .replace(['\r', '\n'], "");
    let escaped = raw
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('`', "\\`")
        .replace('$', "\\$")
        .replace('%', "%%");
    let exec_quoted = format!("\"{}\"", escaped);
    let clean_name = display_name.replace(['\r', '\n'], " ");
    let clean_desc = description.replace(['\r', '\n'], " ");
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Comment={desc}\n\
         Exec={exec}\n\
         Terminal=false\n\
         Categories=Office;Finance;\n\
         Keywords=pos;billing;gst;invoice;retail;tilvo;\n",
        name = clean_name,
        desc = clean_desc,
        exec = exec_quoted
    )
}

#[cfg(not(target_os = "windows"))]
pub fn ensure_os_app_registration(db_path: &str, version: &str, force: bool) -> Result<Option<String>, String> {
    if !cfg!(target_os = "linux") {
        return Ok(None);
    }
    let exe_path = env::current_exe().map_err(|e| format!("Cannot resolve current exe: {}", e))?;
    let Some(menu_path) = applications_entry_path() else {
        return Ok(None);
    };
    let desktop_shortcut = linux_desktop_shortcut_path();

    let display = app_display_name();
    let expected_prefix = marker_prefix(&exe_path, version, display);
    let marker = marker_path(db_path);

    if !force && menu_path.is_file() {
        let desk_ok = desktop_shortcut
            .as_ref()
            .map(|p| p.is_file())
            .unwrap_or(true);
        if desk_ok {
            if let Ok(existing) = fs::read_to_string(&marker) {
                if let Some((hdr, _, _)) = parse_marker(&existing) {
                    if hdr == expected_prefix {
                        return Ok(None);
                    }
                }
            }
        }
    }

    if let Some(parent) = menu_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create applications dir: {}", e))?;
    }
    let content = format_desktop_entry(&exe_path, display, app_description());
    fs::write(&menu_path, &content)
        .map_err(|e| format!("Failed to write desktop entry: {}", e))?;

    let mut notes = vec![format!("Menu: {}", menu_path.display())];
    let mut desk_str = String::new();
    if let Some(desk_path) = &desktop_shortcut {
        if fs::write(desk_path, &content).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(desk_path, fs::Permissions::from_mode(0o755));
            }
            desk_str = desk_path.display().to_string();
            notes.push(format!("Desktop: {}", desk_str));
        }
    }

    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let payload = marker_payload_with_targets(
        &exe_path,
        version,
        display,
        &desk_str,
        &menu_path.display().to_string(),
    );
    let _ = fs::write(&marker, &payload);

    Ok(Some(format!(
        "Registered OS shortcuts ({}) -> {}",
        notes.join(" | "),
        exe_path.display()
    )))
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn format_pick_folder_vbs() -> &'static str {
    // Opens native Windows Shell folder browser dialog (Win7 SP1 - Win11) with no console window.
    // Outputs UTF-8 path (or empty file when cancelled) to WScript.Arguments(0).
    "\
Option Explicit\r\n\
Dim sh, folder, outPath, title, path\r\n\
outPath = WScript.Arguments(0)\r\n\
title = WScript.Arguments(1)\r\n\
Set sh = CreateObject(\"Shell.Application\")\r\n\
On Error Resume Next\r\n\
Set folder = sh.BrowseForFolder(0, title, &H0051, 0)\r\n\
On Error GoTo 0\r\n\
path = \"\"\r\n\
If Not folder Is Nothing Then\r\n\
  On Error Resume Next\r\n\
  path = folder.Self.Path\r\n\
  On Error GoTo 0\r\n\
End If\r\n\
WriteOut outPath, path\r\n\
\r\n\
Sub WriteOut(p, text)\r\n\
  On Error Resume Next\r\n\
  Dim stm, fso, f\r\n\
  Set stm = CreateObject(\"ADODB.Stream\")\r\n\
  If Err.Number = 0 Then\r\n\
    stm.Type = 2\r\n\
    stm.Charset = \"utf-8\"\r\n\
    stm.Open\r\n\
    stm.WriteText text\r\n\
    stm.SaveToFile p, 2\r\n\
    Dim saveErr\r\n\
    saveErr = Err.Number\r\n\
    stm.Close\r\n\
    If saveErr = 0 Then\r\n\
      On Error GoTo 0\r\n\
      Exit Sub\r\n\
    End If\r\n\
  End If\r\n\
  Err.Clear\r\n\
  Set fso = CreateObject(\"Scripting.FileSystemObject\")\r\n\
  Set f = fso.CreateTextFile(p, True, False)\r\n\
  If Err.Number = 0 Then\r\n\
    f.Write text\r\n\
    f.Close\r\n\
  End If\r\n\
  Err.Clear\r\n\
  On Error GoTo 0\r\n\
End Sub\r\n"
}

#[cfg(target_os = "windows")]
pub fn pick_folder_dialog(title: &str, db_path: &str) -> Result<Option<String>, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    let nonce = format!(
        "{}_{}",
        std::process::id(),
        pos_core::security::try_random_hex(4).unwrap_or_else(|_| "0".to_string())
    );
    let script_dir = Path::new(db_path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(env::temp_dir);
    let _ = fs::create_dir_all(&script_dir);
    let vbs_path = script_dir.join(format!("tilvo_pick_folder_{}.vbs", nonce));
    let out_path = script_dir.join(format!("tilvo_pick_folder_{}.txt", nonce));
    fs::write(&vbs_path, format_pick_folder_vbs())
        .map_err(|e| format!("Failed to prepare folder dialog script: {}", e))?;
    let safe_title = if title.trim().is_empty() {
        "Select Database Backup Folder"
    } else {
        title.trim()
    };
    let status = Command::new("wscript.exe")
        .args(["//B", "//NoLogo"])
        .arg(&vbs_path)
        .arg(&out_path)
        .arg(safe_title)
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = fs::remove_file(&vbs_path);
    match status {
        Ok(_) => {
            let raw = fs::read_to_string(&out_path).unwrap_or_default();
            let _ = fs::remove_file(&out_path);
            let cleaned = raw.trim_start_matches('\u{feff}').trim().to_string();
            if cleaned.is_empty() {
                Ok(None)
            } else {
                Ok(Some(cleaned))
            }
        }
        Err(e) => {
            let _ = fs::remove_file(&out_path);
            Err(format!("Failed to launch folder picker: {}", e))
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn pick_folder_dialog(title: &str, _db_path: &str) -> Result<Option<String>, String> {
    use std::process::Command;
    let safe_title = if title.trim().is_empty() {
        "Select Database Backup Folder"
    } else {
        title.trim()
    };
    let mut last_err: Option<String> = None;
    if let Ok(out) = Command::new("zenity")
        .args(["--file-selection", "--directory", &format!("--title={}", safe_title)])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok(if p.is_empty() { None } else { Some(p) });
        }
        if out.status.code() == Some(1) {
            return Ok(None);
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        last_err = Some(if stderr.is_empty() {
            format!("zenity failed with status {}", out.status)
        } else {
            stderr
        });
    }
    if let Ok(out) = Command::new("kdialog")
        .args(["--getexistingdirectory", ".", "--title", safe_title])
        .output()
    {
        if out.status.success() {
            let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return Ok(if p.is_empty() { None } else { Some(p) });
        }
        if out.status.code() == Some(1) {
            return Ok(None);
        }
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        last_err = Some(if stderr.is_empty() {
            format!("kdialog failed with status {}", out.status)
        } else {
            stderr
        });
    }
    if let Some(err) = last_err {
        return Err(format!(
            "Could not open native folder dialog ({}). Please type or paste the backup folder path.",
            err
        ));
    }
    Err("No native folder dialog utility found on this system. Please type or paste the backup folder path.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_and_desktop_entry_format() {
        let exe = Path::new("/opt/Tilvo Smart Bills/pos_server");
        let payload = marker_payload_with_targets(
            exe,
            "1.0.5",
            "Tilvo Smart Bills",
            r"C:\Users\Shop\OneDrive\Desktop\Tilvo Smart Bills.lnk",
            r"C:\Users\Shop\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Tilvo Smart Bills.lnk",
        );
        let (hdr, desk, menu) = parse_marker(&payload).expect("valid marker");
        assert_eq!(
            hdr,
            "v2-desktop+menu|/opt/Tilvo Smart Bills/pos_server|1.0.5|Tilvo Smart Bills"
        );
        assert_eq!(
            desk.as_deref(),
            Some(r"C:\Users\Shop\OneDrive\Desktop\Tilvo Smart Bills.lnk")
        );
        assert_eq!(
            menu.as_deref(),
            Some(r"C:\Users\Shop\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Tilvo Smart Bills.lnk")
        );

        let d = format_desktop_entry(exe, "Tilvo Smart Bills", "Offline GST Retail POS");
        assert!(d.contains("Name=Tilvo Smart Bills\n"));
        assert!(d.contains("Exec=\"/opt/Tilvo Smart Bills/pos_server\"\n"));
        assert!(d.contains("Keywords=pos;billing;gst;invoice;retail;tilvo;\n"));
        assert!(d.is_ascii());
    }

    #[test]
    fn windows_vbs_template_targets_desktop_and_start_menu() {
        let vbs = format_windows_shortcuts_vbs();
        assert!(vbs.is_ascii());
        assert!(vbs.contains("SpecialFolders(\"Desktop\")"));
        assert!(vbs.contains("SpecialFolders(\"Programs\")"));
        assert!(vbs.contains("SaveShortcut(deskLnk, \"DESKTOP\")"));
        assert!(vbs.contains("SaveShortcut(menuLnk, \"MENU\")"));
        assert!(vbs.contains("\"_OK=\""));
        assert!(vbs.contains("ADODB.Stream"));
        assert!(vbs.contains("lnk.WindowStyle = 1"));
    }

    #[test]
    fn shortcut_report_parser_handles_bom_and_partial_errors() {
        let raw = "\u{feff}DESKTOP_OK=C:\\Users\\A\\OneDrive\\Desktop\\Tilvo Smart Bills.lnk\r\nMENU_ERR=Access denied\r\n";
        let rep = parse_shortcut_report(raw);
        assert_eq!(
            rep.desktop_ok.as_deref(),
            Some(r"C:\Users\A\OneDrive\Desktop\Tilvo Smart Bills.lnk")
        );
        assert_eq!(rep.desktop_err, None);
        assert_eq!(rep.menu_ok, None);
        assert_eq!(rep.menu_err.as_deref(), Some("Access denied"));
    }

    #[test]
    fn edition_names_match_feature() {
        if cfg!(feature = "demo") {
            assert_eq!(app_display_name(), "Tilvo Smart Bills Demo");
            assert_eq!(canonical_exe_name(), "TilvoSmartBills-Demo.exe");
            assert_eq!(windows_shortcut_filename(), "Tilvo Smart Bills Demo.lnk");
        } else {
            assert_eq!(app_display_name(), "Tilvo Smart Bills");
            assert_eq!(canonical_exe_name(), "TilvoSmartBills.exe");
            assert_eq!(windows_shortcut_filename(), "Tilvo Smart Bills.lnk");
        }
    }
}
