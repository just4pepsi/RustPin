//! 非 Windows / 非 macOS 目标平台的最小占位实现（为后续 Linux X11 / Wayland 接入预留）。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalRect};

use crate::error::PlatformError;
use crate::hotkey_parse::ParsedHotKey;
use crate::traits::{
    AutoStartMode, ClipboardContent, ClipboardService, DialogService, DisplayService, HotKeyHandle,
    InstanceLock, Platform, SnapWindow, SystemService, TrayHandle, TrayMenuState, WindowHandle,
    WindowService,
};

pub struct StubInstance;

impl InstanceLock for StubInstance {
    fn acquire() -> Result<Self, PlatformError> {
        Ok(Self)
    }
}

pub struct StubHotKey {
    id: i32,
    label: String,
}

impl HotKeyHandle for StubHotKey {
    fn register(
        _owner: WindowHandle,
        _id: i32,
        _parsed: &ParsedHotKey,
    ) -> Result<Self, PlatformError> {
        Err(PlatformError::Unsupported("global hotkey"))
    }

    fn id(&self) -> i32 {
        self.id
    }

    fn label(&self) -> &str {
        &self.label
    }
}

pub struct StubTray;

impl TrayHandle for StubTray {
    fn create(_owner: WindowHandle, _tooltip: &str) -> Result<Self, PlatformError> {
        Err(PlatformError::Unsupported("system tray"))
    }

    fn update_tooltip(&self, _tooltip: &str) {}

    fn show_notification(&self, _title: &str, _message: &str) -> bool {
        false
    }

    fn show_context_menu(_owner: WindowHandle, _state: &TrayMenuState<'_>) {}
}

#[derive(Debug, Default, Clone, Copy)]
pub struct StubPlatform;

impl ClipboardService for StubPlatform {
    fn write_image(&self, _frame: &CapturedFrame) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("clipboard image write"))
    }

    fn write_text(&self, _text: &str) -> Result<(), PlatformError> {
        Err(PlatformError::Unsupported("clipboard text write"))
    }

    fn read_content(&self) -> Result<Option<ClipboardContent>, PlatformError> {
        Err(PlatformError::Unsupported("clipboard read"))
    }

    fn start_clipboard_listener(&self, _owner: WindowHandle) -> Result<(), PlatformError> {
        // 后续 Linux 通过 X11 / Wayland 剪贴板监听接入。
        Err(PlatformError::Unsupported("clipboard listener"))
    }

    fn stop_clipboard_listener(&self, _owner: WindowHandle) {}
}

impl DialogService for StubPlatform {
    fn pick_save_png_path(&self, _owner: WindowHandle) -> Result<Option<PathBuf>, PlatformError> {
        Err(PlatformError::Unsupported("save PNG dialog"))
    }

    fn save_png(
        &self,
        _owner: WindowHandle,
        _frame: &CapturedFrame,
    ) -> Result<Option<PathBuf>, PlatformError> {
        Err(PlatformError::Unsupported("save PNG dialog"))
    }

    fn pick_folder(
        &self,
        _owner: WindowHandle,
        _title: &str,
        _initial_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        None
    }

    fn pick_file(
        &self,
        _owner: WindowHandle,
        _title: &str,
        _filter: &str,
        _initial_path: Option<&Path>,
    ) -> Option<PathBuf> {
        None
    }

    fn save_file(
        &self,
        _owner: WindowHandle,
        _title: &str,
        _filter: &str,
        _def_ext: &str,
        _default_name: &str,
        _initial_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        None
    }
}

impl DisplayService for StubPlatform {
    fn enable_hidpi(&self) {}

    fn enumerate_monitors(&self) -> Result<Vec<MonitorInfo>, PlatformError> {
        Err(PlatformError::Unsupported("monitor enumeration"))
    }
}

impl WindowService for StubPlatform {
    fn enumerate_visible_windows(&self, _virtual_bounds: PhysicalRect) -> Vec<SnapWindow> {
        Vec::new()
    }

    fn collect_window_elements(
        &self,
        targets: &[(isize, PhysicalRect)],
        _cancel: &AtomicBool,
    ) -> Vec<Vec<PhysicalRect>> {
        vec![Vec::new(); targets.len()]
    }
}

impl SystemService for StubPlatform {
    fn trim_working_set(&self) {}

    fn local_datetime_stamp(&self) -> String {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        format!("unix-{secs}")
    }

    fn local_time_offset_secs(&self) -> i64 {
        0
    }

    fn default_app_data_dir(&self) -> PathBuf {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            return PathBuf::from(xdg).join("rustpin");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".config").join("rustpin");
        }
        PathBuf::from("RustPinData")
    }

    fn default_pictures_dir(&self) -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        let pictures = PathBuf::from(home).join("Pictures");
        pictures.is_dir().then_some(pictures)
    }

    fn system_prefers_dark(&self) -> bool {
        false
    }

    fn set_auto_start(&self, _mode: AutoStartMode) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "auto-start is not implemented on this platform",
        ))
    }

    fn reveal_in_file_manager(&self, _path: &Path) -> std::io::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "file manager reveal is not implemented on this platform",
        ))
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
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
}

impl Platform for StubPlatform {
    type Instance = StubInstance;
    type HotKey = StubHotKey;
    type Tray = StubTray;

    fn name(&self) -> &'static str {
        "unsupported"
    }
}
