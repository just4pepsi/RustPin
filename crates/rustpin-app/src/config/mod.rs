//! 应用配置持久化模块。
//!
//! 职责划分：
//! - mod.rs：[AnnotationPrefs]、[AppConfig] 结构定义、默认值、读写入口与外部配置转换；
//! - `toml_io`：零依赖手写 TOML 序列化与反序列化；
//! - migrate：配置与数据根目录切换及迁移逻辑；
//! - keys：字符串转义、主题色校验与枚举 key 互转。

mod keys;
mod migrate;
mod shortcuts;
mod toml_io;
mod toolbar;

#[allow(unused_imports)]
pub use keys::{normalize_theme_color, parse_theme_color, HistoryRetention, NotificationMode};
pub use migrate::DataDirSwitchOutcome;
pub use shortcuts::{
    current_pin_hotkey, current_system_shortcuts, find_shortcut_conflict, matches_system_key,
    matches_system_mouse, reset_global_shortcuts, reset_system_shortcuts, set_shortcut_value,
    shortcut_meta, sync_runtime_pin_hotkey, sync_runtime_system_shortcuts, SystemShortcuts,
};
pub use toolbar::{
    current_demo_toolbar_visible_actions, current_record_toolbar_visible_slots,
    current_toolbar_visible_actions, default_demo_toolbar_order, default_record_toolbar_hidden,
    default_record_toolbar_order, default_toolbar_order, move_visible_toolbar_item_for,
    normalize_toolbar_hidden, normalize_toolbar_hidden_for, normalize_toolbar_order,
    normalize_toolbar_order_for, set_toolbar_item_visible_for, sync_runtime_toolbar_layouts,
    toolbar_action_group, toolbar_slot_meta_for, ToolbarKind,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};
use rustpin_ocr::{
    AiApiProtocol, AiVisionOcrConfig, LocalOcrConfig, OcrConfig, OcrProviderKind, PpOcrConfig,
    TranslationConfig, TranslationProviderKind, WindowsOcrConfig,
};
use rustpin_platform::{
    atomic_write_file, auto_start_needs_sync, default_app_data_dir, is_builtin_admin_account,
    is_process_elevated, local_datetime_stamp, set_auto_start, AutoStartMode,
    DEFAULT_CAPTURE_HOTKEY, DEFAULT_CLIPBOARD_POPUP_HOTKEY, DEFAULT_PIN_HOTKEY,
    DEFAULT_QUICK_COPY_HOTKEY, DEFAULT_QUICK_TRANSLATE_HOTKEY, DEFAULT_TOGGLE_PINS_HOTKEY,
};

use crate::canvas::{
    ArrowStyle, BlendMode, LineStyle, MosaicEffect, ShapeKind, StepFormat, StrokeMode,
    COLOR_PALETTE, DEFAULT_HIGHLIGHTER_COLOR, DEFAULT_SPOTLIGHT_OPACITY,
};

use self::migrate::resolve_initial_data_dir;

pub(super) const DATA_DIR_POINTER_FILE: &str = ".data_dir";

pub(super) static ACTIVE_DATA_DIR: OnceLock<RwLock<PathBuf>> = OnceLock::new();
/// 标注工具样式持久化偏好（粗细、颜色、线型、箭头、圆角、字号、序号、马赛克、水印与子工具记忆）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationPrefs {
    pub palette: [Rgba; 6],
    pub color: Rgba,
    pub thickness: u32,
    pub shape_kind: ShapeKind,
    pub shape_filled: bool,
    pub shape_corner_radius: u32,
    pub line_style: LineStyle,
    pub arrow_style: ArrowStyle,
    pub text_size: u32,
    pub text_font: String,
    pub text_bold: bool,
    pub text_italic: bool,
    pub text_outline: bool,
    pub step_format: StepFormat,
    pub step_size: u32,
    pub mosaic_mode: StrokeMode,
    pub mosaic_effect: MosaicEffect,
    pub mosaic_strength: u32,
    pub mosaic_brush_size: u32,
    pub eraser_mode: StrokeMode,
    pub eraser_size: u32,
    pub watermark_text: String,
    pub watermark_color: Rgba,
    pub watermark_size: u32,
    pub watermark_opacity: u8,
    pub watermark_angle: i32,
    pub watermark_spacing: u32,
    pub arrow_group_polyline: bool,
    pub text_group_watermark: bool,
    pub shape_group_spotlight: bool,
    pub pen_group_highlighter: bool,
    pub spotlight_opacity: u8,
    pub spotlight_outlined: bool,
    pub highlighter_color: Rgba,
    pub highlighter_mode: StrokeMode,
    pub highlighter_blend: BlendMode,
    pub highlighter_thickness: u32,
}

impl Default for AnnotationPrefs {
    fn default() -> Self {
        Self {
            palette: COLOR_PALETTE,
            color: Rgba::new(0xD9, 0x4B, 0x38, 0xFF),
            thickness: 6,
            shape_kind: ShapeKind::Rect,
            shape_filled: false,
            shape_corner_radius: 0,
            line_style: LineStyle::Solid,
            arrow_style: ArrowStyle::OpenSingle,
            text_size: 50,
            text_font: String::new(),
            text_bold: true,
            text_italic: false,
            text_outline: true,
            step_format: StepFormat::Arabic,
            step_size: 36,
            mosaic_mode: StrokeMode::Rect,
            mosaic_effect: MosaicEffect::Pixelate,
            mosaic_strength: 14,
            mosaic_brush_size: 24,
            eraser_mode: StrokeMode::Brush,
            eraser_size: 16,
            watermark_text: "仅供内部使用".into(),
            watermark_color: Rgba::new(0x88, 0x90, 0x9E, 0xFF),
            watermark_size: 24,
            watermark_opacity: 28,
            watermark_angle: -30,
            watermark_spacing: 90,
            arrow_group_polyline: false,
            text_group_watermark: false,
            shape_group_spotlight: false,
            pen_group_highlighter: false,
            spotlight_opacity: DEFAULT_SPOTLIGHT_OPACITY,
            spotlight_outlined: false,
            highlighter_color: DEFAULT_HIGHLIGHTER_COLOR,
            highlighter_mode: StrokeMode::Brush,
            highlighter_blend: BlendMode::Multiply,
            highlighter_thickness: 12,
        }
    }
}

/// 自动保存文件名默认模板（`{{...}}` 内支持日期时间格式串与占位符）。
pub const DEFAULT_SAVE_NAME_TEMPLATE: &str = "RustPin_{{YYYY-MM-DD_HH-mm-ss}}";

/// 应用全局持久化配置（零外部序列化依赖，以标准 TOML 键值落盘至 `%APPDATA%\RustPin\config.toml`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub auto_save: bool,
    /// 工具栏「保存」主按钮是否默认执行快速保存（直存到 `save_dir`，关闭时为弹出另存为对话框）。
    pub save_quick_mode: bool,
    pub save_dir: String,
    /// 自动保存与录屏文件名模板（不含扩展名），支持 `{{YYYY}}`、`{{MM}}`、`{{DD}}`、`{{HH}}`、`{{mm}}`、`{{ss}}`、`{{date}}`、`{{time}}`、`{{datetime}}`、`{{timestamp}}`。
    pub save_name_template: String,
    pub pin_card_style: String,
    /// 贴图边框颜色（空串表示跟随主题色，否则为 `#RRGGBB`）。
    pub pin_border_color: String,
    /// 贴图边框粗细（物理像素 `0..=6`，`0` 表示无边框，默认 `1`）。
    pub pin_border_width: u8,
    /// 贴图与 F1 截图统一的圆角档位（`0..=100`，对应 `0..=200px` 物理圆角，`0` 表示直角）。
    pub pin_corner_radius: u8,
    /// 双击贴图行为：`none`（无）/ `dock`（图片贴边）/ `copy`（复制图片）/ `copy_and_close`（复制并关闭）/ `close`（关闭图片）。
    pub pin_double_click: String,
    /// 拖动贴图到屏幕顶边时的自动收起行为：`none`（无）/ `snap`（吸附）。
    pub pin_top_edge_dock: String,
    pub pin_default_topmost: bool,
    pub ocr_engine: String,
    pub ocr_fallback_windows: bool,
    pub local_ocr_bridge: String,
    pub local_ocr_exe: String,
    pub local_ocr_dir: String,
    pub pp_ocr_worker: String,
    pub pp_ocr_models: String,
    pub pp_ocr_model_size: String,
    pub ai_ocr_protocol: String,
    pub ai_ocr_endpoint: String,
    pub ai_ocr_model: String,
    pub ai_ocr_api_key: String,
    /// 独立翻译引擎：`ai` / `deepl` / `baidu` / `custom`。
    pub translation_provider: String,
    /// 翻译目标语言：`auto` / `zh-CN` / `en` / `ja` / `ko`。
    pub translation_target_lang: String,
    /// 旧版翻译接口地址（仅用于迁移旧配置）。
    pub translation_endpoint: String,
    /// 旧版翻译 API Key（仅用于迁移旧配置）。
    pub translation_api_key: String,
    /// 百度翻译 App ID。
    pub translation_app_id: String,
    /// AI 翻译模型名称。
    pub translation_model: String,
    /// AI 翻译接口地址。
    pub translation_ai_endpoint: String,
    /// AI 翻译模型名称。
    pub translation_ai_model: String,
    /// AI 翻译 API Key。
    pub translation_ai_api_key: String,
    /// DeepL 自定义接口地址。
    pub translation_deepl_endpoint: String,
    /// DeepL API Key。
    pub translation_deepl_api_key: String,
    /// 百度翻译 App ID。
    pub translation_baidu_app_id: String,
    /// 百度翻译密钥。
    pub translation_baidu_secret_key: String,
    /// 腾讯机器翻译 Secret ID。
    pub translation_tencent_secret_id: String,
    /// 腾讯机器翻译 Secret Key。
    pub translation_tencent_secret_key: String,
    /// 腾讯机器翻译地域。
    pub translation_tencent_region: String,
    /// 有道翻译应用 ID。
    pub translation_youdao_app_id: String,
    /// 有道翻译应用密钥。
    pub translation_youdao_secret_key: String,
    /// 火山翻译 Access Key。
    pub translation_volcano_access_key: String,
    /// 火山翻译 Secret Key。
    pub translation_volcano_secret_key: String,
    /// 微软翻译 API Key。
    pub translation_microsoft_key: String,
    /// 微软翻译资源地域。
    pub translation_microsoft_region: String,
    pub auto_start: bool,
    /// 是否以管理员权限运行（Windows 开启后配合自启自动走免 UAC 任务计划程序）。
    pub run_as_admin: bool,
    /// 最近一次登记开机自启时的可执行文件路径（用于便携版移动目录后自动接管）。
    pub auto_start_exe: String,
    /// 是否在启动进入系统托盘后显示提示通知。
    pub notify_on_startup: bool,
    /// 常规成功/完成通知方式：`silent` / `icon_check` / `popup`（默认 `popup`，兼容旧版本）。
    pub notification_mode: String,
    /// 历史记录保留时长：`7d`（7 天）/ `30d`（30 天）/ `forever`（永久，默认）。
    pub history_retention: String,
    /// 界面主题模式：`light` / `dark` / `system`。
    pub theme_mode: String,
    /// 系统主强调色（`#RRGGBB`），驱动按钮、开关、选区高亮与工具栏激活态。
    pub theme_accent: String,
    /// 应用图标样式：`default` / `light` / `violet` / `emerald` / `coral` / `custom`。
    pub app_icon: String,
    /// 界面表面中性色调预设：`neutral`（默认清灰）/ `cool`（冷调蓝灰）/ `warm`（暖调纸感）/ `oled`（极黑高对比）。
    pub theme_surface: String,
    /// 全局工具栏缩放倍率（百分比 `80..=135`，默认 `100`）。
    pub toolbar_scale: u16,
    /// 工具栏圆角风格：`sharp`（硬朗）/ `standard`（标准）/ `round`（圆润）。
    pub toolbar_radius_style: String,
    /// 工具栏背景不透明度（百分比 `80..=100`，默认 `98`）。
    pub toolbar_opacity: u8,
    /// 截图主工具栏自定义按钮顺序（16 个槽位键名）。
    pub toolbar_order: Vec<String>,
    /// 截图主工具栏被隐藏的按钮键名集合。
    pub toolbar_hidden: Vec<String>,
    /// 录屏工具栏标注排自定义按钮顺序（12 个槽位键名）。
    pub record_toolbar_order: Vec<String>,
    /// 录屏工具栏标注排被隐藏的按钮键名集合。
    pub record_toolbar_hidden: Vec<String>,
    /// 演示工具栏自定义按钮顺序（14 个槽位键名）。
    pub demo_toolbar_order: Vec<String>,
    /// 演示工具栏被隐藏的按钮键名集合。
    pub demo_toolbar_hidden: Vec<String>,
    /// 设置中心主按钮色（旧版兼容字段），支持 #RRGGBB 或 #RRGGBBAA。
    pub theme_button_color: String,
    /// 主按钮悬停色。
    pub theme_button_hover_color: String,
    /// 卡片、弹层和下拉菜单边框色。
    pub theme_border_color: String,
    /// 输入框、次级按钮和复选框边界色。
    pub theme_control_border_color: String,
    /// 检查更新源：`cnb` / `github`。
    pub update_source: String,
    /// 启动时自动检查新版本并展示托盘/红点/桌面提醒（关闭后仍可手动检查更新）。
    pub auto_check_update: bool,
    /// 用户选择暂不提醒的版本标签（例如 `v0.4.0`）。
    pub ignored_update_version: String,
    /// 自动检查频率：`daily` / `weekly` / `manual`。
    pub update_check_interval: String,
    /// 最近一次成功检查的 Unix 时间戳（秒）。
    pub last_check_time: u64,
    /// 跳过提醒的版本标签。
    pub skipped_version: String,
    /// 最近一次已弹窗提醒并进入冷却的版本标签（仅非空时写入）。
    pub update_snoozed_version: String,
    /// 该版本下次允许再次弹窗提醒的 Unix 时间戳（秒，仅非零时写入）。
    pub update_snooze_until: u64,
    /// 更新源条件请求缓存标识。
    pub update_etag: String,
    /// 下次自动重试时间及连续失败次数。
    pub update_retry_at: u64,
    pub update_failures: u8,
    pub show_shortcut_guide: bool,
    pub capture_cursor: bool,
    pub default_window_snap: bool,
    pub hotkey_capture: String,
    pub hotkey_quick_copy: String,
    /// 延迟截图全局快捷键对应的倒计时秒数（默认 3 秒）。
    pub delayed_capture_secs: u32,
    /// 延迟截图的全局快捷键，留空表示未绑定。
    pub hotkey_delayed_capture: String,
    /// 截取全屏的全局快捷键，留空表示未绑定。
    pub hotkey_fullscreen: String,
    /// 屏幕录制的全局快捷键，留空表示未绑定。
    pub hotkey_record: String,
    /// 演示画布的全局快捷键，留空表示未绑定。
    pub hotkey_demo_canvas: String,
    /// 图片编辑器的全局快捷键，留空表示未绑定。
    pub hotkey_image_editor: String,
    pub hotkey_pin: String,
    pub hotkey_toggle_pins: String,
    /// 恢复上次关闭贴图的全局快捷键，留空表示未绑定。
    pub hotkey_restore_pin: String,
    /// 打开历史记录的全局快捷键，留空表示未绑定。
    pub hotkey_open_history: String,
    /// 打开快捷剪贴板弹窗的全局快捷键（默认 `Alt+V`，留空表示未绑定）。
    pub hotkey_clipboard_popup: String,
    /// 打开快捷翻译弹窗的全局快捷键（默认 `Alt+C`，留空表示未绑定）。
    pub hotkey_quick_translate: String,
    /// 应用内系统快捷键配置（通用操作 / 截图与标注 / 录屏控制）。
    pub sys_shortcuts: SystemShortcuts,
    pub recent_colors: Vec<String>,
    pub last_selection: Option<PhysicalRect>,
    /// 设置中心窗口上次拖动后的物理坐标（左上角）；`None` 表示首次打开时按主屏工作区居中。
    pub settings_window_pos: Option<PhysicalPoint>,
    pub annotation: AnnotationPrefs,
    /// 上次录屏选择的开始前延迟（秒）：0 / 1 / 2 / 3 / 5 / 10，默认 0（无延迟）。
    pub record_delay_secs: u32,
    /// 上次录屏选择的容器格式：`mp4` / `gif`，默认 `mp4`。
    pub record_format: String,
    /// 上次录屏选择的帧率（15 / 24 / 30 / 60），默认最高帧率 60。
    pub record_fps: u32,
    /// 上次录屏是否开启系统声音采集。
    pub record_system_audio: bool,
    /// 上次录屏是否开启麦克风录音。
    pub record_mic_audio: bool,
    /// 上次录屏是否开启键鼠实时提示 HUD。
    pub record_show_input_hud: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            auto_save: false,
            save_quick_mode: false,
            save_dir: default_save_dir().to_string_lossy().into_owned(),
            save_name_template: DEFAULT_SAVE_NAME_TEMPLATE.into(),
            pin_card_style: "elevated".into(),
            pin_border_color: String::new(),
            pin_border_width: 1,
            pin_corner_radius: 0,
            pin_double_click: "close".into(),
            pin_top_edge_dock: "none".into(),
            pin_default_topmost: true,
            record_delay_secs: 0,
            record_format: "mp4".into(),
            record_fps: 60,
            record_system_audio: true,
            record_mic_audio: false,
            record_show_input_hud: true,
            ocr_engine: "local".into(),
            ocr_fallback_windows: true,
            local_ocr_bridge: String::new(),
            local_ocr_exe: String::new(),
            local_ocr_dir: String::new(),
            pp_ocr_worker: String::new(),
            pp_ocr_models: Self::default_app_data_dir()
                .join("models")
                .join("ppocr")
                .join("v6")
                .join("tiny")
                .to_string_lossy()
                .into_owned(),
            pp_ocr_model_size: "tiny".into(),
            ai_ocr_protocol: "openai".into(),
            ai_ocr_endpoint: String::new(),
            ai_ocr_model: String::new(),
            ai_ocr_api_key: String::new(),
            translation_provider: "ai".into(),
            translation_target_lang: "auto".into(),
            translation_endpoint: String::new(),
            translation_api_key: String::new(),
            translation_app_id: String::new(),
            translation_model: String::new(),
            translation_ai_endpoint: String::new(),
            translation_ai_model: String::new(),
            translation_ai_api_key: String::new(),
            translation_deepl_endpoint: String::new(),
            translation_deepl_api_key: String::new(),
            translation_baidu_app_id: String::new(),
            translation_baidu_secret_key: String::new(),
            translation_tencent_secret_id: String::new(),
            translation_tencent_secret_key: String::new(),
            translation_tencent_region: "ap-guangzhou".into(),
            translation_youdao_app_id: String::new(),
            translation_youdao_secret_key: String::new(),
            translation_volcano_access_key: String::new(),
            translation_volcano_secret_key: String::new(),
            translation_microsoft_key: String::new(),
            translation_microsoft_region: String::new(),
            auto_start: false,
            run_as_admin: false,
            auto_start_exe: String::new(),
            notify_on_startup: true,
            notification_mode: NotificationMode::default().as_key().into(),
            history_retention: HistoryRetention::default().as_key().into(),
            theme_mode: "system".into(),
            theme_accent: crate::theme::DEFAULT_ACCENT_HEX.into(),
            app_icon: "default".into(),
            theme_surface: "neutral".into(),
            toolbar_scale: crate::theme::DEFAULT_TOOLBAR_SCALE,
            toolbar_radius_style: "standard".into(),
            toolbar_opacity: crate::theme::DEFAULT_TOOLBAR_OPACITY,
            toolbar_order: default_toolbar_order(),
            toolbar_hidden: Vec::new(),
            record_toolbar_order: default_record_toolbar_order(),
            record_toolbar_hidden: default_record_toolbar_hidden(),
            demo_toolbar_order: default_demo_toolbar_order(),
            demo_toolbar_hidden: Vec::new(),
            theme_button_color: "#2589FF".into(),
            theme_button_hover_color: "#1976EB".into(),
            theme_border_color: "#E2E6ED".into(),
            theme_control_border_color: "#D8DEE8".into(),
            update_source: "cnb".into(),
            auto_check_update: true,
            ignored_update_version: String::new(),
            update_check_interval: "daily".into(),
            last_check_time: 0,
            skipped_version: String::new(),
            update_snoozed_version: String::new(),
            update_snooze_until: 0,
            update_etag: String::new(),
            update_retry_at: 0,
            update_failures: 0,
            show_shortcut_guide: true,
            capture_cursor: false,
            default_window_snap: false,
            hotkey_capture: DEFAULT_CAPTURE_HOTKEY.into(),
            hotkey_quick_copy: DEFAULT_QUICK_COPY_HOTKEY.into(),
            delayed_capture_secs: 3,
            hotkey_delayed_capture: String::new(),
            hotkey_fullscreen: String::new(),
            hotkey_record: String::new(),
            hotkey_demo_canvas: String::new(),
            hotkey_image_editor: String::new(),
            hotkey_pin: DEFAULT_PIN_HOTKEY.into(),
            hotkey_toggle_pins: DEFAULT_TOGGLE_PINS_HOTKEY.into(),
            hotkey_restore_pin: String::new(),
            hotkey_open_history: String::new(),
            hotkey_clipboard_popup: DEFAULT_CLIPBOARD_POPUP_HOTKEY.into(),
            hotkey_quick_translate: DEFAULT_QUICK_TRANSLATE_HOTKEY.into(),
            sys_shortcuts: SystemShortcuts::default(),
            recent_colors: Vec::new(),
            last_selection: None,
            settings_window_pos: None,
            annotation: AnnotationPrefs::default(),
        }
    }
}

impl AppConfig {
    /// 获取默认配置与数据根目录（由当前平台实现决定）。
    pub fn default_app_data_dir() -> PathBuf {
        default_app_data_dir()
    }

    /// 获取当前生效的配置与数据根目录（默认 `%APPDATA%\RustPin`，可通过设置迁移至自定义路径）。
    pub fn app_data_dir() -> PathBuf {
        let lock = ACTIVE_DATA_DIR.get_or_init(|| RwLock::new(resolve_initial_data_dir()));
        lock.read()
            .map(|p| p.clone())
            .unwrap_or_else(|_| Self::default_app_data_dir())
    }

    pub fn config_path() -> PathBuf {
        Self::app_data_dir().join("config.toml")
    }

    /// 截图自动保存与录屏成品输出目录（统一派生自 `<DataDir>\pictures`，不可单独更改）。
    pub fn pictures_dir() -> PathBuf {
        Self::app_data_dir().join("pictures")
    }

    /// PP-OCR 模型目录（统一派生自 `<DataDir>\models\ppocr\v6\<size>`）。
    pub fn pp_ocr_models_dir(size: &str) -> PathBuf {
        let normalized =
            if size.eq_ignore_ascii_case("small") || size.eq_ignore_ascii_case("middle") {
                "small"
            } else {
                "tiny"
            };
        Self::app_data_dir()
            .join("models")
            .join("ppocr")
            .join("v6")
            .join(normalized)
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_toml_str(&content)
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::config_path();
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        // 所有保存都在主线程合并最新配置；锁和同目录原子替换避免半写入文件。
        static SAVE_LOCK: Mutex<()> = Mutex::new(());
        let _guard = SAVE_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        atomic_write_file(path, self.to_toml_string().as_bytes())
    }

    /// 更新结果只在 UI 线程合并，不让网络线程覆盖其他用户设置。
    pub fn record_update_check(&mut self, check: &crate::updater::ReleaseCheck, automatic: bool) {
        if let crate::updater::UpdateCheckResult::Failed(error) = &check.result {
            if automatic {
                self.update_failures = self.update_failures.saturating_add(1).min(3);
                self.update_retry_at = crate::update_schedule::unix_now().saturating_add(
                    crate::update_schedule::retry_delay(
                        self.update_failures,
                        &self.update_check_interval,
                        self.last_check_time,
                    ),
                );
                tracing::warn!(%error, failures = self.update_failures, "automatic update check failed; retry scheduled");
            }
        } else {
            self.last_check_time = crate::update_schedule::unix_now();
            self.update_retry_at = 0;
            self.update_failures = 0;
            if let Some(etag) = &check.etag {
                self.update_etag.clone_from(etag);
            }
        }
    }

    /// 记录最近取色值（去重并置顶，最多保留 10 条）。
    pub fn push_recent_color(&mut self, color: &str) {
        let trimmed = color.trim();
        if trimmed.is_empty() {
            return;
        }
        self.recent_colors
            .retain(|c| !c.eq_ignore_ascii_case(trimmed));
        self.recent_colors.insert(0, trimmed.to_string());
        self.recent_colors.truncate(10);
    }

    /// 将应用持久化配置转换为 `rustpin-ocr` 运行时配置。
    pub fn to_ocr_config(&self) -> OcrConfig {
        let provider = match self.ocr_engine.as_str() {
            "windows" => OcrProviderKind::WindowsNative,
            "pp_ocr" => OcrProviderKind::PpOcr,
            "ai" => OcrProviderKind::AiVision,
            _ => OcrProviderKind::LocalOcr,
        };
        let opt_path = |s: &str| {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        };
        OcrConfig {
            provider,
            fallback_to_windows: self.ocr_fallback_windows,
            local: LocalOcrConfig {
                ocr_exe_path: opt_path(&self.local_ocr_exe),
                runtime_dir: opt_path(&self.local_ocr_dir),
                bridge_exe: opt_path(&self.local_ocr_bridge),
            },
            windows: WindowsOcrConfig::default(),
            pp_ocr: PpOcrConfig {
                model_dir: Some(Self::pp_ocr_models_dir(&self.pp_ocr_model_size)),
                model_size: self.pp_ocr_model_size.clone(),
                ..PpOcrConfig::default()
            },
            ai_vision: AiVisionOcrConfig {
                protocol: AiApiProtocol::from_key(&self.ai_ocr_protocol),
                endpoint: self.ai_ocr_endpoint.trim().to_string(),
                api_key: self.ai_ocr_api_key.trim().to_string(),
                model: self.ai_ocr_model.trim().to_string(),
                ..AiVisionOcrConfig::default()
            },
        }
    }

    /// 将应用持久化配置转换为独立的 `rustpin-ocr` 翻译运行时配置。
    pub fn to_translation_config(&self) -> TranslationConfig {
        let (endpoint, api_key, app_id, model, secret_key, region) =
            match self.translation_provider.as_str() {
                "deepl" => (
                    self.translation_deepl_endpoint.as_str(),
                    self.translation_deepl_api_key.as_str(),
                    "",
                    "",
                    "",
                    "",
                ),
                "baidu" => (
                    "",
                    self.translation_baidu_secret_key.as_str(),
                    self.translation_baidu_app_id.as_str(),
                    "",
                    "",
                    "",
                ),
                "tencent" => (
                    "",
                    "",
                    self.translation_tencent_secret_id.as_str(),
                    "",
                    self.translation_tencent_secret_key.as_str(),
                    self.translation_tencent_region.as_str(),
                ),
                "youdao" => (
                    "",
                    self.translation_youdao_secret_key.as_str(),
                    self.translation_youdao_app_id.as_str(),
                    "",
                    "",
                    "",
                ),
                "volcano" => (
                    "",
                    "",
                    self.translation_volcano_access_key.as_str(),
                    "",
                    self.translation_volcano_secret_key.as_str(),
                    "",
                ),
                "microsoft" => (
                    "",
                    self.translation_microsoft_key.as_str(),
                    "",
                    "",
                    "",
                    self.translation_microsoft_region.as_str(),
                ),
                _ => (
                    self.translation_ai_endpoint.as_str(),
                    self.translation_ai_api_key.as_str(),
                    "",
                    self.translation_ai_model.as_str(),
                    "",
                    "",
                ),
            };
        TranslationConfig {
            provider: TranslationProviderKind::from_key(&self.translation_provider),
            target_lang: if self.translation_target_lang.trim().is_empty() {
                "auto".into()
            } else {
                self.translation_target_lang.trim().to_string()
            },
            endpoint: endpoint.trim().to_string(),
            api_key: api_key.trim().to_string(),
            app_id: app_id.trim().to_string(),
            model: model.trim().to_string(),
            secret_key: secret_key.trim().to_string(),
            region: region.trim().to_string(),
        }
    }

    fn migrate_legacy_translation_fields(&mut self) {
        if self.translation_provider == "custom" {
            self.translation_provider = "ai".into();
        }
        match self.translation_provider.as_str() {
            "ai" => {
                if self.translation_ai_endpoint.is_empty() {
                    self.translation_ai_endpoint
                        .clone_from(&self.translation_endpoint);
                }
                if self.translation_ai_model.is_empty() {
                    self.translation_ai_model
                        .clone_from(&self.translation_model);
                }
                if self.translation_ai_api_key.is_empty() {
                    self.translation_ai_api_key
                        .clone_from(&self.translation_api_key);
                }
            }
            "deepl" => {
                if self.translation_deepl_endpoint.is_empty() {
                    self.translation_deepl_endpoint
                        .clone_from(&self.translation_endpoint);
                }
                if self.translation_deepl_api_key.is_empty() {
                    self.translation_deepl_api_key
                        .clone_from(&self.translation_api_key);
                }
            }
            "baidu" => {
                if self.translation_baidu_app_id.is_empty() {
                    self.translation_baidu_app_id
                        .clone_from(&self.translation_app_id);
                }
                if self.translation_baidu_secret_key.is_empty() {
                    self.translation_baidu_secret_key
                        .clone_from(&self.translation_api_key);
                }
            }
            _ => {}
        }
    }

    /// 按当前命名模板生成录屏成品文件名（不含目录）。
    pub fn format_record_filename(&self, ext: &str) -> String {
        let stem = self.render_save_name_stem();
        format!("{stem}.{ext}")
    }

    pub fn render_save_name_stem(&self) -> String {
        let local_stamp = local_datetime_stamp();
        let unix_ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        render_save_name_template(&self.save_name_template, &local_stamp, unix_ts)
    }
    /// 计算当前配置对应的开机自启模式。
    pub fn effective_auto_start_mode(&self) -> AutoStartMode {
        resolve_auto_start_mode(self.auto_start, self.run_as_admin)
    }
}

/// 根据开关状态推导平台开机自启模式。
pub const fn resolve_auto_start_mode(enabled: bool, run_as_admin: bool) -> AutoStartMode {
    if !enabled {
        AutoStartMode::Disabled
    } else if run_as_admin {
        AutoStartMode::Elevated
    } else {
        AutoStartMode::Standard
    }
}

/// 按双轨策略同步当前平台开机自启设置，返回本次登记的可执行文件路径（关闭时为空串）。
pub fn apply_auto_start(enabled: bool, run_as_admin: bool) -> std::io::Result<String> {
    let mode = resolve_auto_start_mode(enabled, run_as_admin);
    set_auto_start(mode)?;
    if enabled {
        Ok(std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default())
    } else {
        Ok(String::new())
    }
}

/// 启动期自动校准自启项：便携版换目录时自动接管，老版本注册表自启项自动迁移为 `.lnk` 或计划任务。
pub fn sync_auto_start_on_launch(cfg: &mut AppConfig) {
    if !cfg.auto_start {
        return;
    }
    let mode = cfg.effective_auto_start_mode();
    if mode == AutoStartMode::Elevated && !is_builtin_admin_account() && !is_process_elevated() {
        // 未处于提权状态时不覆写，避免误删高权限计划任务或反复报错。
        return;
    }
    if !auto_start_needs_sync(mode, &cfg.auto_start_exe) {
        return;
    }
    match apply_auto_start(true, cfg.run_as_admin) {
        Ok(exe_path) => {
            if cfg.auto_start_exe != exe_path {
                cfg.auto_start_exe = exe_path;
                if let Err(err) = cfg.save() {
                    tracing::warn!("failed to persist auto_start_exe after launch sync: {err}");
                }
            }
        }
        Err(err) => {
            tracing::warn!("failed to sync auto-start on launch: {err}");
        }
    }
}

/// 渲染文件名模板中的 `{{...}}` 日期时间占位符。
///
/// 支持：
/// - 快捷别名：`{{date}}`、`{{time}}`、`{{datetime}}`、`{{timestamp}}`
/// - 格式表达式（可自由组合，如 `{{YYYY-MM-DD_HH-mm-ss}}`、`{{YYYYMMDD_HHmmss}}`）：
///   `YYYY`、`YY`、`MM`、`DD`、`HH`、`mm`、`ss`
pub fn render_save_name_template(template: &str, local_stamp: &str, unix_ts: u64) -> String {
    let tpl = if template.trim().is_empty() {
        DEFAULT_SAVE_NAME_TEMPLATE
    } else {
        template.trim()
    };
    let (date, time) = local_stamp
        .split_once('_')
        .unwrap_or((local_stamp, "00-00-00"));
    let mut date_parts = date.split('-');
    let yyyy = date_parts.next().unwrap_or("0000");
    let yy = yyyy.get(2..).unwrap_or(yyyy);
    let mm = date_parts.next().unwrap_or("00");
    let dd = date_parts.next().unwrap_or("00");
    let mut time_parts = time.split('-');
    let hh = time_parts.next().unwrap_or("00");
    let min = time_parts.next().unwrap_or("00");
    let ss = time_parts.next().unwrap_or("00");

    let mut out = String::with_capacity(tpl.len() + 16);
    let mut rest = tpl;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        let Some(end) = after_open.find("}}") else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let raw_token = &after_open[..end];
        let token = raw_token.trim();
        match token {
            "date" => out.push_str(date),
            "time" => out.push_str(time),
            "datetime" => out.push_str(local_stamp),
            "timestamp" => out.push_str(&unix_ts.to_string()),
            _ => {
                if let Some(formatted) = format_datetime_token(token, yyyy, yy, mm, dd, hh, min, ss)
                {
                    out.push_str(&formatted);
                } else {
                    out.push_str("{{");
                    out.push_str(raw_token);
                    out.push_str("}}");
                }
            }
        }
        rest = &after_open[end + 2..];
    }
    out.push_str(rest);
    out
}

#[allow(clippy::too_many_arguments)]
fn format_datetime_token(
    token: &str,
    yyyy: &str,
    yy: &str,
    mm: &str,
    dd: &str,
    hh: &str,
    min: &str,
    ss: &str,
) -> Option<String> {
    let mut out = String::with_capacity(token.len() + 8);
    let mut matched = false;
    let mut i = 0;
    let bytes = token.as_bytes();
    while i < bytes.len() {
        let rem = &token[i..];
        if rem.starts_with("YYYY") {
            out.push_str(yyyy);
            i += 4;
            matched = true;
        } else if rem.starts_with("YY") {
            out.push_str(yy);
            i += 2;
            matched = true;
        } else if rem.starts_with("MM") {
            out.push_str(mm);
            i += 2;
            matched = true;
        } else if rem.starts_with("DD") {
            out.push_str(dd);
            i += 2;
            matched = true;
        } else if rem.starts_with("HH") {
            out.push_str(hh);
            i += 2;
            matched = true;
        } else if rem.starts_with("mm") {
            out.push_str(min);
            i += 2;
            matched = true;
        } else if rem.starts_with("ss") {
            out.push_str(ss);
            i += 2;
            matched = true;
        } else if let Some(ch) = rem.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    matched.then_some(out)
}

/// 延迟截图快捷键可选的倒计时秒数。
pub const DELAYED_CAPTURE_OPTIONS: [u32; 7] = [1, 2, 3, 5, 10, 15, 30];

/// 将延迟截图秒数映射为下拉框索引（未匹配时回退到 3 秒）。
pub fn delayed_capture_secs_to_index(secs: u32) -> i32 {
    DELAYED_CAPTURE_OPTIONS
        .iter()
        .position(|&s| s == secs)
        .unwrap_or(2) as i32
}

fn default_save_dir() -> PathBuf {
    AppConfig::default_app_data_dir().join("pictures")
}

/// 在 `dir` 下生成不覆盖已有文件的 PNG 路径；重名时依次追加 `_2`、`_3`……后缀。
pub fn unique_png_path(dir: &Path, stem: &str) -> PathBuf {
    let candidate = dir.join(format!("{stem}.png"));
    if !candidate.exists() {
        return candidate;
    }
    let mut index = 2u32;
    loop {
        let next = dir.join(format!("{stem}_{index}.png"));
        if !next.exists() {
            return next;
        }
        index = index.saturating_add(1);
    }
}

#[cfg(test)]
mod save_name_tests {
    use super::*;

    #[test]
    fn render_template_replaces_datetime_tokens() {
        assert_eq!(
            render_save_name_template(
                DEFAULT_SAVE_NAME_TEMPLATE,
                "2026-12-28_11-38-28",
                1798429108
            ),
            "RustPin_2026-12-28_11-38-28"
        );
        assert_eq!(
            render_save_name_template("RustPin_{{YYYYMMDD_HHmmss}}", "2026-12-28_11-38-28", 0),
            "RustPin_20261228_113828"
        );
        assert_eq!(
            render_save_name_template(
                "Shot_{{date}}_{{time}}_{{timestamp}}",
                "2026-12-28_11-38-28",
                1798429108
            ),
            "Shot_2026-12-28_11-38-28_1798429108"
        );
        assert_eq!(
            render_save_name_template("{{YYYY}}{{MM}}{{DD}}_{{unknown}}", "2026-12-28_11-38-28", 0),
            "20261228_{{unknown}}"
        );
        assert_eq!(
            render_save_name_template("", "2026-12-28_11-38-28", 0),
            "RustPin_2026-12-28_11-38-28"
        );
    }

    #[test]
    fn unique_png_path_appends_suffix_on_collision() {
        let dir = std::env::temp_dir().join(format!(
            "rustpin_unique_save_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let p1 = unique_png_path(&dir, "RustPin_test");
        assert_eq!(p1, dir.join("RustPin_test.png"));
        fs::write(&p1, b"1").unwrap();

        let p2 = unique_png_path(&dir, "RustPin_test");
        assert_eq!(p2, dir.join("RustPin_test_2.png"));
        fs::write(&p2, b"2").unwrap();

        let p3 = unique_png_path(&dir, "RustPin_test");
        assert_eq!(p3, dir.join("RustPin_test_3.png"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_quick_mode_roundtrips_toml() {
        let mut cfg = AppConfig::default();
        assert!(!cfg.save_quick_mode);
        cfg.save_quick_mode = true;
        let toml = cfg.to_toml_string();
        assert!(toml.contains("save_quick_mode = true"));
        let parsed = AppConfig::from_toml_str(&toml);
        assert!(parsed.save_quick_mode);
    }
}
