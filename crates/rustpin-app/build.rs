use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    #[cfg(target_os = "windows")]
    {
        let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
        let assets_dir = manifest_dir.join("../../assets");
        let manifest = assets_dir.join("app.manifest");
        let rc_file = assets_dir.join("app.rc");
        let icon_file = assets_dir.join("icon.ico");

        println!("cargo:rerun-if-changed={}", manifest.display());
        println!("cargo:rerun-if-changed={}", rc_file.display());
        println!("cargo:rerun-if-changed={}", icon_file.display());

        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
            println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());

            if rc_file.exists() && icon_file.exists() {
                embed_icon_resource(&rc_file);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn embed_icon_resource(rc_file: &Path) {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let res_file = out_dir.join("app.res");

    let rc_exe = find_rc_exe().expect("无法找到 Windows SDK rc.exe，无法嵌入应用图标资源");
    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/fo")
        .arg(&res_file)
        .arg(rc_file)
        .status()
        .unwrap_or_else(|err| panic!("执行 rc.exe 失败 ({}): {err}", rc_exe.display()));

    assert!(status.success(), "rc.exe 编译 {} 失败", rc_file.display());
    println!("cargo:rustc-link-arg={}", res_file.display());
}

#[cfg(target_os = "windows")]
fn find_rc_exe() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }

    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };

    let mut candidates = Vec::new();
    for root in [
        r"C:\Program Files (x86)\Windows Kits\10\bin",
        r"C:\Program Files\Windows Kits\10\bin",
    ] {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let candidate = entry.path().join(arch).join("rc.exe");
            if candidate.is_file() {
                candidates.push(candidate);
            }
        }
    }
    candidates.sort();
    candidates.pop()
}
