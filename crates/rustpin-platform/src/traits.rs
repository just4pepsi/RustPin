//! `rustpin-platform` 跨平台核心 Trait 与公共数据类型定义。
//!
//! 约束：本模块严禁引入任何 OS 专属类型（如 Win32 `HWND` 或 macOS `NSWindow`），
//! 以保证 Windows、macOS 及未来 Linux/Wayland 后端共享同一套最小核心接口。

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use rustpin_core::{CapturedFrame, MonitorInfo, PhysicalRect};

use crate::error::PlatformError;
use crate::hotkey_parse::ParsedHotKey;

/// 平台无关的原生窗口句柄包装（Windows 为 `HWND`，macOS 为 `NSWindow*` 数值地址）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct WindowHandle(pub isize);

impl WindowHandle {
    pub const NONE: Self = Self(0);

    pub const fn new(raw: isize) -> Self {
        Self(raw)
    }

    pub const fn is_none(self) -> bool {
        self.0 == 0
    }

    pub const fn as_raw(self) -> isize {
        self.0
    }
}

/// 剪贴板内容枚举。
#[derive(Debug, Clone)]
pub enum ClipboardContent {
    Image(CapturedFrame),
    Text(String),
}

/// 按 Z 轴顺序保存的顶层窗口及其内部 UI 控件区域集合。
#[derive(Debug, Clone)]
pub struct SnapWindow {
    pub handle: isize,
    pub bounds: PhysicalRect,
    pub elements: Vec<PhysicalRect>,
}

/// 托盘上下文菜单展示所需的快照状态。
#[derive(Debug, Clone)]
pub struct TrayMenuState<'a> {
    pub capture_hotkey: &'a str,
    pub quick_copy_hotkey: Option<&'a str>,
    pub record_hotkey: Option<&'a str>,
    pub pin_hotkey: Option<&'a str>,
    pub toggle_pins_hotkey: Option<&'a str>,
    pub pins_hidden: bool,
    pub recent_colors: &'a [String],
    pub available_update: Option<&'a str>,
}

/// 单实例锁守卫 Trait（Drop 时自动释放）。
pub trait InstanceLock: Sized + Send {
    fn acquire() -> Result<Self, PlatformError>;
}

/// 全局快捷键注册守卫 Trait（Drop 时自动注销）。
pub trait HotKeyHandle: Sized + Send {
    fn register(owner: WindowHandle, id: i32, parsed: &ParsedHotKey)
        -> Result<Self, PlatformError>;
    fn id(&self) -> i32;
    fn label(&self) -> &str;
}

/// 系统托盘图标与菜单 Trait（Drop 时自动移除）。
pub trait TrayHandle: Sized {
    fn create(owner: WindowHandle, tooltip: &str) -> Result<Self, PlatformError>;
    fn update_tooltip(&self, tooltip: &str);
    /// 动态更换托盘图标（`rgba` 为直通 RGBA8 像素；传入 `None` 恢复默认内置图标）。
    fn set_icon_rgba(&mut self, _width: u32, _height: u32, _rgba: Option<&[u8]>) -> bool {
        false
    }
    fn show_notification(&self, title: &str, message: &str) -> bool;
    fn show_context_menu(owner: WindowHandle, state: &TrayMenuState<'_>);
}

/// 剪贴板读写与变更监听服务 Trait。
pub trait ClipboardService {
    fn write_image(&self, frame: &CapturedFrame) -> Result<(), PlatformError>;
    fn write_text(&self, text: &str) -> Result<(), PlatformError>;
    fn read_content(&self) -> Result<Option<ClipboardContent>, PlatformError>;
    /// 注册系统剪贴板变更监听（绑定至平台消息桥接窗口；未实现的平台默认返回 `Unsupported`）。
    fn start_clipboard_listener(&self, owner: WindowHandle) -> Result<(), PlatformError>;
    /// 注销系统剪贴板变更监听。
    fn stop_clipboard_listener(&self, owner: WindowHandle);
    /// 抓取当前前台窗口中用户划选的文本（未实现的平台默认返回 `None`）。
    fn capture_selected_text(&self) -> Option<String> {
        None
    }
}

/// 原生文件/目录对话框服务 Trait。
pub trait DialogService {
    /// 仅弹出原生 PNG 保存路径选择对话框，不执行编码或落盘，便于调用方异步准备图像。
    fn pick_save_png_path(&self, owner: WindowHandle) -> Result<Option<PathBuf>, PlatformError>;

    fn save_png(
        &self,
        owner: WindowHandle,
        frame: &CapturedFrame,
    ) -> Result<Option<PathBuf>, PlatformError>;

    fn pick_folder(
        &self,
        owner: WindowHandle,
        title: &str,
        initial_dir: Option<&Path>,
    ) -> Option<PathBuf>;

    /// `filter` 使用双 `\0` 结尾的描述/通配符对，例如 `"TOML (*.toml)\0*.toml\0\0"`；
    /// 非 Windows 后端可自行解析扩展名列表。
    fn pick_file(
        &self,
        owner: WindowHandle,
        title: &str,
        filter: &str,
        initial_path: Option<&Path>,
    ) -> Option<PathBuf>;

    fn save_file(
        &self,
        owner: WindowHandle,
        title: &str,
        filter: &str,
        def_ext: &str,
        default_name: &str,
        initial_dir: Option<&Path>,
    ) -> Option<PathBuf>;

    /// 使用系统原生解码器将本地图片文件解码为 32 位 BGRA 帧（Windows 通过 WIC 支持常见格式）。
    fn decode_image_file(&self, _path: &Path) -> Result<CapturedFrame, PlatformError> {
        Err(PlatformError::Unsupported("native image decode"))
    }
}

/// 显示器枚举与 DPI 能力 Trait。
pub trait DisplayService {
    fn enable_hidpi(&self);
    fn enumerate_monitors(&self) -> Result<Vec<MonitorInfo>, PlatformError>;
}

/// 桌面窗口与 UI 元素吸附探测 Trait（Wayland 等受限环境下可返回空列表）。
pub trait WindowService {
    fn enumerate_visible_windows(&self, virtual_bounds: PhysicalRect) -> Vec<SnapWindow>;
    fn collect_window_elements(
        &self,
        targets: &[(isize, PhysicalRect)],
        cancel: &AtomicBool,
    ) -> Vec<Vec<PhysicalRect>>;
}

/// 开机自启模式（Windows 支持普通启动文件夹 `.lnk` 与管理员免 UAC 计划任务双轨）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoStartMode {
    /// 关闭开机自启并清理历史残留项。
    Disabled,
    /// 普通权限自启（Windows 写入启动文件夹 `.lnk`，不写入注册表）。
    Standard,
    /// 管理员免 UAC 自启（Windows 注册最高权限计划任务；内置 Administrator 自动降级为普通轨）。
    Elevated,
}

/// 通用系统集成服务 Trait（目录、主题、自启、文件管理器定位、原子写、时间、内存）。
pub trait SystemService {
    fn trim_working_set(&self);
    fn local_datetime_stamp(&self) -> String;
    /// 返回本地时区相对 UTC 的秒数偏移（例如东八区为 `+28800`）。
    fn local_time_offset_secs(&self) -> i64;
    fn default_app_data_dir(&self) -> PathBuf;
    fn default_pictures_dir(&self) -> Option<PathBuf>;
    fn system_prefers_dark(&self) -> bool;
    fn set_auto_start(&self, mode: AutoStartMode) -> std::io::Result<()>;
    /// 判断系统侧自启项是否需要与当前配置和可执行文件路径重新同步。
    fn auto_start_needs_sync(&self, expected_mode: AutoStartMode, recorded_exe: &str) -> bool {
        if expected_mode == AutoStartMode::Disabled {
            return false;
        }
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let exe_str = exe.to_string_lossy();
        recorded_exe.is_empty() || recorded_exe != exe_str.as_ref()
    }
    /// 查询当前进程是否以管理员（提权）身份运行。
    fn is_process_elevated(&self) -> bool {
        false
    }
    /// 查询当前登录账户是否为 Windows 内置 Administrator（不受 UAC 过滤）。
    fn is_builtin_admin_account(&self) -> bool {
        false
    }
    /// 以管理员权限重新拉起当前可执行文件（返回 `Ok(false)` 表示用户取消授权）。
    fn spawn_elevated(&self, _args: &str) -> std::io::Result<bool> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "elevated relaunch is not supported on this platform",
        ))
    }
    fn reveal_in_file_manager(&self, path: &Path) -> std::io::Result<()>;
    fn atomic_write_file(&self, path: &Path, data: &[u8]) -> std::io::Result<()>;
    /// 等待桌面合成器完成当前帧提交（Windows 调用 `DwmFlush`，其他平台默认短休眠）。
    fn wait_compositor_frame(&self);
    /// 判断用户当前是否处于全屏应用、演示模式或系统忙碌状态（用于推迟非紧急桌面提醒）。
    fn is_user_busy_or_fullscreen(&self) -> bool {
        false
    }
}

/// 聚合的最小跨平台后端 Trait。
///
/// 通过关联类型绑定当前目标平台的零成本具体实现，
/// 构建某一平台时其他平台模块不会参与编译或链接。
pub trait Platform:
    ClipboardService + DialogService + DisplayService + WindowService + SystemService + Sync + 'static
{
    type Instance: InstanceLock;
    type HotKey: HotKeyHandle;
    type Tray: TrayHandle;

    /// 当前编译的目标平台名称（如 `"windows"`、`"macos"`、`"unsupported"`）。
    fn name(&self) -> &'static str;
}
