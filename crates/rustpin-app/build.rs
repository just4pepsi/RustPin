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

            // 将按需使用的重型图形、多媒体、网络与对话框系统 DLL 设为延迟加载，
            // 降低静默常驻托盘时的初始内存占用与冷启动时间。
            const DELAYLOAD_DLLS: &[&str] = &[
                "d2d1.dll",
                "d3d11.dll",
                "dxgi.dll",
                "dwrite.dll",
                "mfplat.dll",
                "mfreadwrite.dll",
                "winhttp.dll",
                "comdlg32.dll",
                "imm32.dll",
            ];
            println!("cargo:rustc-link-lib=delayimp");
            println!("cargo:rustc-link-arg-bin=rustpin=/IGNORE:4199");
            for dll in DELAYLOAD_DLLS {
                println!("cargo:rustc-link-arg-bin=rustpin=/DELAYLOAD:{dll}");
            }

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
fn windows_sdk_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Ok(dir) = std::env::var("WindowsSdkDir") {
        let dir = dir.trim();
        if !dir.is_empty() {
            roots.push(PathBuf::from(dir));
        }
    }

    // 自定义安装盘符（如 D:\Windows Kits\10）不会出现在 Program Files 默认路径下，
    // 优先以官方注册表项 KitsRoot10 定位，兼容任意 SDK 安装位置。
    use std::os::windows::process::CommandExt;
    if let Ok(output) = Command::new("reg")
        .args([
            "query",
            r"HKLM\SOFTWARE\Microsoft\Windows Kits\Installed Roots",
            "/v",
            "KitsRoot10",
        ])
        .creation_flags(0x0800_0000)
        .output()
    {
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            if let Some((_, value)) = line.split_once("REG_SZ") {
                let path = value.trim();
                if !path.is_empty() {
                    roots.push(PathBuf::from(path));
                }
            }
        }
    }

    roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10"));
    roots.push(PathBuf::from(r"C:\Program Files\Windows Kits\10"));
    roots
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
    for root in windows_sdk_roots() {
        let bin_root = if root.file_name().is_some_and(|n| n == "bin") {
            root
        } else {
            root.join("bin")
        };
        let Ok(entries) = std::fs::read_dir(&bin_root) else {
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
