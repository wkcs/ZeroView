use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let icon_path = manifest_dir
        .join("..")
        .join("..")
        .join("assets")
        .join("icons")
        .join("zeroview.ico");
    println!("cargo:rerun-if-changed={}", icon_path.display());
    println!("cargo:rerun-if-env-changed=GPUI_FXC_PATH");
    println!("cargo:rerun-if-env-changed=RC");

    if !icon_path.exists() {
        println!(
            "cargo:warning=ZeroView icon not found at {}, skipping Windows resource embedding",
            icon_path.display()
        );
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let rc_path = out_dir.join("zeroview.rc");
    let res_path = out_dir.join("zeroview.res");

    let major = env::var("CARGO_PKG_VERSION_MAJOR").unwrap_or_else(|_| "0".into());
    let minor = env::var("CARGO_PKG_VERSION_MINOR").unwrap_or_else(|_| "1".into());
    let patch = env::var("CARGO_PKG_VERSION_PATCH").unwrap_or_else(|_| "0".into());
    let pkg_version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());

    // Canonicalize / normalize path with forward slashes so rc.exe handles non-ASCII workspace paths cleanly.
    let icon_rc_path = icon_path.to_string_lossy().replace('\\', "/");

    let rc_content = format!(
        r#"#pragma code_page(65001)

1 ICON "{icon_rc_path}"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "ZeroView"
            VALUE "FileDescription", "ZeroView Markdown Editor & Reader"
            VALUE "FileVersion", "{pkg_version}"
            VALUE "InternalName", "zeroview"
            VALUE "LegalCopyright", "Copyright (C) 2026 ZeroView Contributors (MIT OR Apache-2.0)"
            VALUE "OriginalFilename", "zeroview.exe"
            VALUE "ProductName", "ZeroView"
            VALUE "ProductVersion", "{pkg_version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
    );

    if let Err(err) = fs::write(&rc_path, rc_content) {
        println!("cargo:warning=Failed to write {}: {err}", rc_path.display());
        return;
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "x86_64".into());
    let sdk_arch = if target_arch == "aarch64" {
        "arm64"
    } else {
        "x64"
    };

    if target_env == "gnu" {
        if let Some(windres) =
            find_in_path("x86_64-w64-mingw32-windres").or_else(|| find_in_path("windres"))
        {
            let status = Command::new(&windres)
                .arg(&rc_path)
                .arg("-O")
                .arg("coff")
                .arg("-o")
                .arg(&res_path)
                .status();
            if matches!(status, Ok(s) if s.success()) {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
                return;
            }
        }
        println!("cargo:warning=windres not found, skipping Windows resource embedding");
        return;
    }

    if let Some(rc_exe) = find_rc_exe(sdk_arch) {
        let output = Command::new(&rc_exe)
            .arg("/nologo")
            .arg("/c65001")
            .arg("/fo")
            .arg(&res_path)
            .arg(&rc_path)
            .output();
        match output {
            Ok(out) if out.status.success() && res_path.exists() => {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                let stdout = String::from_utf8_lossy(&out.stdout);
                println!(
                    "cargo:warning=rc.exe failed (status {}): {} {}",
                    out.status,
                    stdout.trim(),
                    stderr.trim()
                );
            }
            Err(err) => {
                println!(
                    "cargo:warning=Failed to execute {}: {err}",
                    rc_exe.display()
                );
            }
        }
    } else {
        println!(
            "cargo:warning=Windows SDK rc.exe not found, zeroview.exe will be built without embedded icon resource"
        );
    }
}

fn find_rc_exe(sdk_arch: &str) -> Option<PathBuf> {
    if let Ok(rc) = env::var("RC") {
        let p = PathBuf::from(rc);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Some(p) = find_in_path("rc.exe").or_else(|| find_in_path("llvm-rc.exe")) {
        return Some(p);
    }

    // Sibling of GPUI_FXC_PATH if provided (Windows Kits bin/<ver>/<arch>/fxc.exe -> rc.exe)
    if let Ok(fxc) = env::var("GPUI_FXC_PATH") {
        if let Some(dir) = Path::new(&fxc).parent() {
            let candidate = dir.join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Search standard Windows Kits 10/11 directories (newest version first)
    let kit_roots = [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"D:\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
    ];
    for root in kit_roots {
        let root_path = Path::new(root);
        if let Ok(entries) = fs::read_dir(root_path) {
            let mut versions: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .collect();
            versions.sort();
            versions.reverse();
            for ver_dir in versions {
                let candidate = ver_dir.join(sdk_arch).join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
                let fallback_x64 = ver_dir.join("x64").join("rc.exe");
                if fallback_x64.is_file() {
                    return Some(fallback_x64);
                }
            }
        }
    }

    None
}

fn find_in_path(exe: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}
