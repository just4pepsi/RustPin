//! macOS 平台具体实现（`flock` / `arboard` / `rfd` / `xcap` / `global-hotkey` / `tray-icon`）。

mod clipboard;
mod dialog;
mod display;
mod hotkey;
mod instance;
mod tray;
mod window;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalRect};

use crate::error::PlatformError;
use crate::traits::{
    AutoStartMode, ClipboardContent, ClipboardService, DialogService, DisplayService, Platform,
    SnapWindow, SystemService, WindowHandle, WindowService,
};

pub use hotkey::MacosHotKey;
pub use instance::MacosInstance;
pub use tray::{
    MacosTray, CAPTURE_DELAY_SECONDS, CMD_CAPTURE, CMD_DELAYED_CAPTURE_BASE, CMD_DEMO_CANVAS,
    CMD_DISABLE_UPDATE_NOTIFY, CMD_EXIT, CMD_FULLSCREEN_CAPTURE, CMD_HISTORY, CMD_IGNORE_UPDATE,
    CMD_IMAGE_EDITOR, CMD_OPEN_SAVE_DIR, CMD_PIN_CLIPBOARD, CMD_QUICK_COPY_CAPTURE,
    CMD_RECENT_COLOR_BASE, CMD_RECORD_SCREEN, CMD_RESTORE_PIN, CMD_SETTINGS, CMD_TOGGLE_PINS,
    CMD_UPDATE, WM_TRAY_ICON,
};

const LAUNCH_AGENT_LABEL: &str = "com.rustpin.app";

/// macOS 平台实现类型（零尺寸类型，无运行时分发开销）。
#[derive(Debug, Default, Clone, Copy)]
pub struct MacosPlatform;

impl ClipboardService for MacosPlatform {
    fn write_image(&self, frame: &CapturedFrame) -> Result<(), PlatformError> {
        clipboard::write_image(frame)
    }

    fn write_text(&self, text: &str) -> Result<(), PlatformError> {
        clipboard::write_text(text)
    }

    fn read_content(&self) -> Result<Option<ClipboardContent>, PlatformError> {
        clipboard::read_content()
    }

    fn start_clipboard_listener(&self, _owner: WindowHandle) -> Result<(), PlatformError> {
        // 后续 macOS 通过 NSPasteboard changeCount 轮询接入。
        Err(PlatformError::Unsupported("clipboard listener"))
    }

    fn stop_clipboard_listener(&self, _owner: WindowHandle) {}
}

impl DialogService for MacosPlatform {
    fn pick_save_png_path(&self, _owner: WindowHandle) -> Result<Option<PathBuf>, PlatformError> {
        let stamp = self.local_datetime_stamp();
        let default_dir = self.default_pictures_dir();
        dialog::pick_save_png_path(&stamp, default_dir.as_deref())
    }

    fn save_png(
        &self,
        _owner: WindowHandle,
        frame: &CapturedFrame,
    ) -> Result<Option<PathBuf>, PlatformError> {
        let stamp = self.local_datetime_stamp();
        let default_dir = self.default_pictures_dir();
        dialog::save_png(frame, &stamp, default_dir.as_deref())
    }

    fn pick_folder(
        &self,
        _owner: WindowHandle,
        title: &str,
        initial_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        dialog::pick_folder(title, initial_dir)
    }

    fn pick_file(
        &self,
        _owner: WindowHandle,
        title: &str,
        filter: &str,
        initial_path: Option<&Path>,
    ) -> Option<PathBuf> {
        dialog::pick_file(title, filter, initial_path)
    }

    fn save_file(
        &self,
        _owner: WindowHandle,
        title: &str,
        filter: &str,
        def_ext: &str,
        default_name: &str,
        initial_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        dialog::save_file(title, filter, def_ext, default_name, initial_dir)
    }
}

impl DisplayService for MacosPlatform {
    fn enable_hidpi(&self) {
        // macOS Retina 缩放由 Info.plist `NSHighResolutionCapable` 与 Cocoa 自动管理。
    }

    fn enumerate_monitors(&self) -> Result<Vec<MonitorInfo>, PlatformError> {
        display::enumerate_monitors()
    }
}

impl WindowService for MacosPlatform {
    fn enumerate_visible_windows(&self, virtual_bounds: PhysicalRect) -> Vec<SnapWindow> {
        window::enumerate_visible_windows(virtual_bounds)
    }

    fn collect_window_elements(
        &self,
        targets: &[(isize, PhysicalRect)],
        _cancel: &AtomicBool,
    ) -> Vec<Vec<PhysicalRect>> {
        // macOS Accessibility 控件树采集将在阶段 3 权限引导落地后按需补齐。
        vec![Vec::new(); targets.len()]
    }
}

impl SystemService for MacosPlatform {
    fn trim_working_set(&self) {
        // macOS 由操作系统自动管理内存回收。
    }

    fn local_datetime_stamp(&self) -> String {
        unix_utc_stamp()
    }

    fn local_time_offset_secs(&self) -> i64 {
        0
    }

    fn default_app_data_dir(&self) -> PathBuf {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("RustPin");
        }
        PathBuf::from("RustPinData")
    }

    fn default_pictures_dir(&self) -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        let pictures = PathBuf::from(home).join("Pictures");
        pictures.is_dir().then_some(pictures)
    }

    fn system_prefers_dark(&self) -> bool {
        Command::new("defaults")
            .args(["read", "-g", "AppleInterfaceStyle"])
            .output()
            .map(|out| {
                out.status.success()
                    && String::from_utf8_lossy(&out.stdout)
                        .trim()
                        .eq_ignore_ascii_case("Dark")
            })
            .unwrap_or(false)
    }

    fn set_auto_start(&self, mode: AutoStartMode) -> std::io::Result<()> {
        let enabled = mode != AutoStartMode::Disabled;
        let Some(home) = std::env::var_os("HOME") else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "HOME environment variable is missing",
            ));
        };
        let plist_path = PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LAUNCH_AGENT_LABEL}.plist"));
        if enabled {
            let exe = std::env::current_exe()?;
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{}</string>
        <string>--auto-start</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#,
                xml_escape(&exe.to_string_lossy())
            );
            self.atomic_write_file(&plist_path, plist.as_bytes())
        } else {
            match fs::remove_file(&plist_path) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(err),
            }
        }
    }

    fn reveal_in_file_manager(&self, path: &Path) -> std::io::Result<()> {
        if path.is_dir() {
            Command::new("open").arg(path).spawn()?;
        } else {
            Command::new("open").args(["-R"]).arg(path).spawn()?;
        }
        Ok(())
    }

    fn atomic_write_file(&self, path: &Path, data: &[u8]) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension(format!("tmp.{}", std::process::id()));
        let result = (|| {
            let mut file = fs::File::create(&temp)?;
            file.write_all(data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }

    fn wait_compositor_frame(&self) {
        // macOS WindowServer 未提供与 DwmFlush 等价的同步阻塞接口，短休眠一帧等待合成提交。
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}

impl Platform for MacosPlatform {
    type Instance = MacosInstance;
    type HotKey = MacosHotKey;
    type Tray = MacosTray;

    fn name(&self) -> &'static str {
        "macos"
    }
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// 零依赖的时间戳兜底（UTC），待需要本地时区时按需接入 `libc::localtime_r`。
fn unix_utc_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let second = tod % 60;
    format!("{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}")
}

/// Howard Hinnant 公历日期换算算法（Unix epoch 天数 -> 年/月/日）。
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}
