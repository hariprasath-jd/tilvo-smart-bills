use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn parse_version_quad(ver: &str) -> (u16, u16, u16, u16) {
    let clean = ver.trim().trim_start_matches('v').trim_start_matches('V');
    let core = clean.split('-').next().unwrap_or(clean);
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(1);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let build = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch, build)
}

fn find_windres(target_arch: &str) -> Option<String> {
    let candidates: &[&str] = match target_arch {
        "x86_64" => &["x86_64-w64-mingw32-windres", "windres"],
        "x86" => &["i686-w64-mingw32-windres", "windres"],
        _ => &["windres"],
    };
    for bin in candidates {
        if Command::new(bin).arg("--version").output().is_ok() {
            return Some((*bin).to_string());
        }
    }
    None
}

fn find_msvc_rc(target_arch: &str) -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }
    let kit_arch = if target_arch == "x86" { "x86" } else { "x64" };
    let bases = [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
    ];
    for base in &bases {
        let base_path = Path::new(base);
        if let Ok(entries) = fs::read_dir(base_path) {
            let mut versions: Vec<PathBuf> = entries
                .filter_map(|e| e.ok().map(|x| x.path()))
                .filter(|p| p.is_dir())
                .collect();
            versions.sort();
            versions.reverse();
            for v in versions {
                let rc = v.join(kit_arch).join("rc.exe");
                if rc.is_file() {
                    return Some(rc);
                }
            }
        }
        let direct = base_path.join(kit_arch).join("rc.exe");
        if direct.is_file() {
            return Some(direct);
        }
    }
    let sdk81 = Path::new(r"C:\Program Files (x86)\Windows Kits\8.1\bin")
        .join(kit_arch)
        .join("rc.exe");
    if sdk81.is_file() {
        return Some(sdk81);
    }
    None
}

fn rc_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\"\"")
}

fn main() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../../src-tauri/icons/icon.ico");
    println!("cargo:rerun-if-env-changed=CARGO_FEATURE_DEMO");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"));
    let icon_path = manifest_dir
        .join("..")
        .join("..")
        .join("src-tauri")
        .join("icons")
        .join("icon.ico");
    let icon_canon = fs::canonicalize(&icon_path).unwrap_or(icon_path);
    // Strip Windows extended-length prefix (\\?\) so rc.exe/windres parse the path cleanly
    let icon_str = {
        let s = icon_canon.to_string_lossy().to_string();
        s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
    };

    let is_demo = env::var("CARGO_FEATURE_DEMO").is_ok();
    let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "1.0.0".to_string());
    let (v1, v2, v3, v4) = parse_version_quad(&version);
    let version_full = format!("{}.{}.{}.{}", v1, v2, v3, v4);

    let product_name = if is_demo {
        "Tilvo Smart Bills Demo"
    } else {
        "Tilvo Smart Bills"
    };
    let file_desc = if is_demo {
        "Tilvo Smart Bills Demo - Sample Retail GST POS"
    } else {
        "Tilvo Smart Bills - Offline GST Retail POS"
    };
    let internal_name = if is_demo {
        "TilvoSmartBillsDemo"
    } else {
        "TilvoSmartBills"
    };
    let orig_filename = match (is_demo, target_arch.as_str()) {
        (false, "x86") => "TilvoSmartBills-x86.exe",
        (false, _) => "TilvoSmartBills.exe",
        (true, "x86") => "TilvoSmartBills-Demo-x86.exe",
        (true, _) => "TilvoSmartBills-Demo.exe",
    };

    let icon_line = if Path::new(&icon_str).is_file() {
        format!("1 ICON \"{}\"\n", rc_escape(&icon_str))
    } else {
        println!(
            "cargo:warning=Icon file not found at {}; building without embedded icon",
            icon_str
        );
        String::new()
    };

    let rc_contents = format!(
        "#pragma code_page(65001)\n\
         {icon_line}\n\
         1 VERSIONINFO\n\
         FILEVERSION {v1},{v2},{v3},{v4}\n\
         PRODUCTVERSION {v1},{v2},{v3},{v4}\n\
         FILEFLAGSMASK 0x3fL\n\
         FILEFLAGS 0x0L\n\
         FILEOS 0x40004L\n\
         FILETYPE 0x1L\n\
         FILESUBTYPE 0x0L\n\
         BEGIN\n\
           BLOCK \"StringFileInfo\"\n\
           BEGIN\n\
             BLOCK \"040904b0\"\n\
             BEGIN\n\
               VALUE \"CompanyName\", \"Tilvo Smart Bills\\0\"\n\
               VALUE \"FileDescription\", \"{file_desc}\\0\"\n\
               VALUE \"FileVersion\", \"{version_full}\\0\"\n\
               VALUE \"InternalName\", \"{internal_name}\\0\"\n\
               VALUE \"LegalCopyright\", \"Copyright (c) Tilvo Smart Bills\\0\"\n\
               VALUE \"OriginalFilename\", \"{orig_filename}\\0\"\n\
               VALUE \"ProductName\", \"{product_name}\\0\"\n\
               VALUE \"ProductVersion\", \"{version}\\0\"\n\
             END\n\
           END\n\
           BLOCK \"VarFileInfo\"\n\
           BEGIN\n\
             VALUE \"Translation\", 0x409, 1200\n\
           END\n\
         END\n",
        icon_line = icon_line,
        v1 = v1,
        v2 = v2,
        v3 = v3,
        v4 = v4,
        file_desc = file_desc,
        version_full = version_full,
        internal_name = internal_name,
        orig_filename = orig_filename,
        product_name = product_name,
        version = version,
    );

    let rc_path = out_dir.join("app.rc");
    fs::write(&rc_path, rc_contents).expect("failed to write app.rc");

    if target_env == "msvc" {
        if let Some(rc_bin) = find_msvc_rc(&target_arch) {
            let res_path = out_dir.join("app.res");
            let status = Command::new(&rc_bin)
                .args([
                    "/nologo",
                    "/fo",
                    &res_path.to_string_lossy(),
                    &rc_path.to_string_lossy(),
                ])
                .status()
                .expect("failed to invoke rc.exe");
            if status.success() {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
            } else {
                println!("cargo:warning=rc.exe failed with status {}", status);
            }
        } else {
            println!("cargo:warning=rc.exe not found; Windows PE icon/version metadata skipped");
        }
    } else if target_env == "gnu" {
        if let Some(windres) = find_windres(&target_arch) {
            let obj_path = out_dir.join("app_res.o");
            let status = Command::new(&windres)
                .args([
                    "-i",
                    &rc_path.to_string_lossy(),
                    "-o",
                    &obj_path.to_string_lossy(),
                    "-O",
                    "coff",
                    "--codepage=65001",
                ])
                .status()
                .expect("failed to invoke windres");
            if status.success() {
                println!("cargo:rustc-link-arg-bins={}", obj_path.display());
            } else {
                println!("cargo:warning={} failed with status {}", windres, status);
            }
        } else {
            println!("cargo:warning=windres not found; Windows PE icon/version metadata skipped");
        }
    }
}
