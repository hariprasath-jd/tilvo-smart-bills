use std::env;
use std::fs;
use std::path::{Path, PathBuf};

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

fn marker_path(db_path: &str) -> PathBuf {
    Path::new(db_path)
        .parent()
        .map(|p| p.join(".os_registered"))
        .unwrap_or_else(|| PathBuf::from(".os_registered"))
}

fn marker_payload(exe_path: &Path, version: &str, display_name: &str) -> String {
    format!("{}|{}|{}", exe_path.to_string_lossy(), version, display_name)
}

#[cfg(target_os = "windows")]
fn start_menu_programs_dir() -> Option<PathBuf> {
    if let Ok(appdata) = env::var("APPDATA") {
        let trimmed = appdata.trim();
        if !trimmed.is_empty() {
            return Some(
                PathBuf::from(trimmed)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
    }
    if let Ok(profile) = env::var("USERPROFILE") {
        let trimmed = profile.trim();
        if !trimmed.is_empty() {
            return Some(
                PathBuf::from(trimmed)
                    .join("AppData")
                    .join("Roaming")
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs"),
            );
        }
    }
    None
}

#[cfg(target_os = "windows")]
pub fn start_menu_shortcut_path() -> Option<PathBuf> {
    start_menu_programs_dir().map(|d| d.join(format!("{}.lnk", app_display_name())))
}

#[cfg(target_os = "windows")]
fn create_windows_shortcut(
    lnk_path: &Path,
    exe_path: &Path,
    work_dir: &Path,
    description: &str,
    db_path: &str,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    if let Some(parent) = lnk_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create Start Menu folder: {}", e))?;
    }

    let script_dir = Path::new(db_path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| env::temp_dir());
    let _ = fs::create_dir_all(&script_dir);
    let vbs_path = script_dir.join("register-shortcut.vbs");

    // Passing paths via WScript.Arguments avoids VBScript string-escaping and encoding issues.
    let vbs = "\
Dim sh, lnk\r\n\
Set sh = CreateObject(\"WScript.Shell\")\r\n\
Set lnk = sh.CreateShortcut(WScript.Arguments(0))\r\n\
lnk.TargetPath = WScript.Arguments(1)\r\n\
lnk.WorkingDirectory = WScript.Arguments(2)\r\n\
lnk.Description = WScript.Arguments(3)\r\n\
lnk.IconLocation = WScript.Arguments(4)\r\n\
lnk.Save\r\n";

    fs::write(&vbs_path, vbs).map_err(|e| format!("Failed to write shortcut script: {}", e))?;

    let icon_loc = format!("{},0", exe_path.to_string_lossy());
    let output = Command::new("wscript.exe")
        .args([
            "//B",
            "//Nologo",
            &vbs_path.to_string_lossy(),
            &lnk_path.to_string_lossy(),
            &exe_path.to_string_lossy(),
            &work_dir.to_string_lossy(),
            description,
            &icon_loc,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    let _ = fs::remove_file(&vbs_path);

    let out = output.map_err(|e| format!("Failed to run wscript.exe: {}", e))?;
    if !out.status.success() {
        return Err(format!("wscript.exe exited with status {}", out.status));
    }
    Ok(())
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
    let dir_str = exe_dir.to_string_lossy().to_string();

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
    let lnk_path = start_menu_shortcut_path()
        .ok_or_else(|| "Cannot resolve Windows Start Menu Programs directory".to_string())?;

    let display = app_display_name();
    let expected = marker_payload(&exe_path, version, display);
    let marker = marker_path(db_path);

    if !force && lnk_path.is_file() {
        if let Ok(existing) = fs::read_to_string(&marker) {
            if existing.trim() == expected {
                return Ok(None);
            }
        }
    }

    create_windows_shortcut(&lnk_path, &exe_path, exe_dir, app_description(), db_path)?;

    let canonical = canonical_exe_name();
    let _ = register_app_paths_key(canonical, &exe_path, exe_dir);
    if let Some(actual_name) = exe_path.file_name().and_then(|s| s.to_str()) {
        if !actual_name.eq_ignore_ascii_case(canonical) && actual_name.to_ascii_lowercase().ends_with(".exe") {
            let _ = register_app_paths_key(actual_name, &exe_path, exe_dir);
        }
    }

    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&marker, &expected);

    Ok(Some(format!(
        "Registered OS Start Menu shortcut: {} -> {}",
        lnk_path.display(),
        exe_path.display()
    )))
}

#[cfg(not(target_os = "windows"))]
fn desktop_entry_path() -> Option<PathBuf> {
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
    let file = if cfg!(feature = "demo") {
        "tilvo-smart-bills-demo.desktop"
    } else {
        "tilvo-smart-bills.desktop"
    };
    Some(base.join("applications").join(file))
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn format_desktop_entry(exe_path: &Path, display_name: &str, description: &str) -> String {
    let exec_quoted = format!("\"{}\"", exe_path.to_string_lossy().replace('"', "\\\""));
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name={name}\n\
         Comment={desc}\n\
         Exec={exec}\n\
         Terminal=false\n\
         Categories=Office;Finance;\n\
         Keywords=pos;billing;gst;invoice;retail;tilvo;\n",
        name = display_name,
        desc = description,
        exec = exec_quoted
    )
}

#[cfg(not(target_os = "windows"))]
pub fn ensure_os_app_registration(db_path: &str, version: &str, force: bool) -> Result<Option<String>, String> {
    if !cfg!(target_os = "linux") {
        return Ok(None);
    }
    let exe_path = env::current_exe().map_err(|e| format!("Cannot resolve current exe: {}", e))?;
    let Some(desktop_path) = desktop_entry_path() else {
        return Ok(None);
    };
    let display = app_display_name();
    let expected = marker_payload(&exe_path, version, display);
    let marker = marker_path(db_path);

    if !force && desktop_path.is_file() {
        if let Ok(existing) = fs::read_to_string(&marker) {
            if existing.trim() == expected {
                return Ok(None);
            }
        }
    }

    if let Some(parent) = desktop_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create applications dir: {}", e))?;
    }
    let content = format_desktop_entry(&exe_path, display, app_description());
    fs::write(&desktop_path, content)
        .map_err(|e| format!("Failed to write desktop entry: {}", e))?;

    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&marker, &expected);

    Ok(Some(format!(
        "Registered desktop launcher entry: {} -> {}",
        desktop_path.display(),
        exe_path.display()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_and_desktop_entry_format() {
        let exe = Path::new("/opt/Tilvo Smart Bills/pos_server");
        let m = marker_payload(exe, "1.0.2", "Tilvo Smart Bills");
        assert_eq!(m, "/opt/Tilvo Smart Bills/pos_server|1.0.2|Tilvo Smart Bills");

        let d = format_desktop_entry(exe, "Tilvo Smart Bills", "Offline GST Retail POS");
        assert!(d.contains("Name=Tilvo Smart Bills\n"));
        assert!(d.contains("Exec=\"/opt/Tilvo Smart Bills/pos_server\"\n"));
        assert!(d.contains("Keywords=pos;billing;gst;invoice;retail;tilvo;\n"));
        assert!(d.is_ascii());
    }

    #[test]
    fn edition_names_match_feature() {
        if cfg!(feature = "demo") {
            assert_eq!(app_display_name(), "Tilvo Smart Bills Demo");
            assert_eq!(canonical_exe_name(), "TilvoSmartBills-Demo.exe");
        } else {
            assert_eq!(app_display_name(), "Tilvo Smart Bills");
            assert_eq!(canonical_exe_name(), "TilvoSmartBills.exe");
        }
    }
}
