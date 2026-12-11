use std::cell::RefCell;
use std::process::Command;

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};
use rustpin_ocr::{create_engine, detect_local_ocr_paths};
use rustpin_platform::{read_clipboard_content, ClipboardContent, PlatformError};
use tracing::{error, info};
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, HDC, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_BACK, VK_CONTROL, VK_ESCAPE, VK_RETURN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetSystemMetrics, RegisterClassW,
    SetForegroundWindow, ShowWindow, CS_HREDRAW, CS_VREDRAW, MINMAXINFO, SM_CXSCREEN, SM_CYSCREEN,
    SW_SHOW, WM_CHAR, WM_DESTROY, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WM_SIZE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    WS_VISIBLE,
};

use crate::config::{apply_auto_start, AppConfig};
use crate::floating_ui::{
    apply_cursor, apply_window_app_icon, blit_surface_with_overlay, draw_modern_button,
    draw_modern_checkbox, draw_modern_dropdown, draw_modern_input, draw_panel_card, mouse_point,
    track_mouse_leave, window_scale_factor, ButtonStyle, ButtonVariant, CursorKind, WM_MOUSELEAVE,
};
use crate::render::Surface;
use crate::text::{FontSet, TextAlign, TextRun, TextStyle};
use crate::theme::{
    PanelTheme, ACCENT, PANEL_CANVAS_BG, PANEL_DIVIDER, SUCCESS_SOFT, SUCCESS_TEXT, TEXT_HINT,
    TOOLBAR_BORDER, TOOLBAR_HOVER, TOOLBAR_ICON, TOOLTIP_KEY_BG, WHITE,
};

const SETTINGS_CLASS: windows::core::PCWSTR = w!("RustPin.SettingsWindow");

const HISTORY_LIMIT_OPTIONS: [(usize, &str); 4] = [
    (20, "保留 20 条"),
    (50, "保留 50 条（推荐）"),
    (100, "保留 100 条"),
    (200, "保留 200 条"),
];

const SNAP_MODE_OPTIONS: [(bool, &str); 2] = [
    (false, "智能最小 UI 元素（推荐）"),
    (true, "仅检测顶层窗口"),
];

const OCR_OPTIONS: [(&str, &str); 4] = [
    ("local", "本地 OCR（默认）"),
    ("windows", "Windows 原生 OCR"),
    ("pp_ocr", "PP-OCR 离线引擎"),
    ("ai", "AI 多模态 OCR"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    System,
    Capture,
    Save,
    Ocr,
    Shortcuts,
    About,
}

impl SettingsTab {
    const ALL: [Self; 6] = [
        Self::System,
        Self::Capture,
        Self::Save,
        Self::Ocr,
        Self::Shortcuts,
        Self::About,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::System => "系统",
            Self::Capture => "截图",
            Self::Save => "保存",
            Self::Ocr => "文字识别",
            Self::Shortcuts => "快捷键",
            Self::About => "关于",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropdownId {
    HistoryLimit,
    SnapMode,
    OcrEngine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputId {
    SaveDir,
    FilePrefix,
    LocalOcrBridge,
    LocalOcrExe,
    LocalOcrDir,
    PpOcrWorker,
    PpOcrModels,
    AiOcrEndpoint,
    AiOcrModel,
    AiOcrApiKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ControlId {
    Tab(SettingsTab),
    ResetDefaults,
    CheckAutoStart,
    CheckAutoSave,
    CheckShowGuide,
    CheckOcrFallback,
    Dropdown(DropdownId),
    DropdownOption(DropdownId, usize),
    Input(InputId),
    OpenConfigDir,
    OpenSaveDir,
    AutoDetectLocalOcr,
}

fn input_field_mut(cfg: &mut AppConfig, id: InputId) -> &mut String {
    match id {
        InputId::SaveDir => &mut cfg.save_dir,
        InputId::FilePrefix => &mut cfg.file_prefix,
        InputId::LocalOcrBridge => &mut cfg.local_ocr_bridge,
        InputId::LocalOcrExe => &mut cfg.local_ocr_exe,
        InputId::LocalOcrDir => &mut cfg.local_ocr_dir,
        InputId::PpOcrWorker => &mut cfg.pp_ocr_worker,
        InputId::PpOcrModels => &mut cfg.pp_ocr_models,
        InputId::AiOcrEndpoint => &mut cfg.ai_ocr_endpoint,
        InputId::AiOcrModel => &mut cfg.ai_ocr_model,
        InputId::AiOcrApiKey => &mut cfg.ai_ocr_api_key,
    }
}

#[derive(Clone, Copy)]
struct HitItem {
    id: ControlId,
    rect: PhysicalRect,
}

struct SettingsState {
    hwnd: HWND,
    scale: f32,
    width: i32,
    height: i32,
    fonts: FontSet,
    bgra: Vec<u8>,
    config: AppConfig,
    tab: SettingsTab,
    scroll_y: i32,
    max_scroll: i32,
    hovered: Option<ControlId>,
    open_dropdown: Option<(DropdownId, PhysicalRect)>,
    focused_input: Option<InputId>,
    tracking: bool,
    saved_notice: Option<&'static str>,
    hits: Vec<HitItem>,
    on_saved: Box<dyn Fn(AppConfig)>,
}

thread_local! {
    static SETTINGS_WIN: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
}

/// 打开或前置统一主题自绘的现代化设置中心窗口。
pub fn open_settings_window(
    current: &AppConfig,
    on_saved: impl Fn(AppConfig) + 'static,
) -> Result<(), PlatformError> {
    let existing = SETTINGS_WIN.with(|s| s.borrow().as_ref().map(|st| st.hwnd));
    if let Some(hwnd) = existing {
        SETTINGS_WIN.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.config = current.clone();
                st.saved_notice = None;
            }
        });
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
        return Ok(());
    }

    let hinst = unsafe { GetModuleHandleW(None)? };
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(settings_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: SETTINGS_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&wc);
    }

    let sx = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let sy = unsafe { GetSystemMetrics(SM_CYSCREEN) };
    let scale = window_scale_factor(HWND::default());
    let win_w = ((900.0 * scale).round() as i32).min(sx - 64).max(720);
    let win_h = ((650.0 * scale).round() as i32).min(sy - 80).max(520);
    let x = ((sx - win_w) / 2).max(16);
    let y = ((sy - win_h) / 2).max(16);

    let hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            SETTINGS_CLASS,
            w!("RustPin 配置"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            hinst,
            None,
        )?
    };
    apply_window_app_icon(hwnd);

    let scale = window_scale_factor(hwnd);
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let cw = (rc.right - rc.left).max(1);
    let ch = (rc.bottom - rc.top).max(1);

    SETTINGS_WIN.with(|slot| {
        *slot.borrow_mut() = Some(SettingsState {
            hwnd,
            scale,
            width: cw,
            height: ch,
            fonts: FontSet::new(scale),
            bgra: vec![0u8; (cw as usize) * (ch as usize) * 4],
            config: current.clone(),
            tab: SettingsTab::System,
            scroll_y: 0,
            max_scroll: 0,
            hovered: None,
            open_dropdown: None,
            focused_input: None,
            tracking: false,
            saved_notice: None,
            hits: Vec::with_capacity(32),
            on_saved: Box::new(on_saved),
        });
    });

    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
    Ok(())
}

fn persist_config(st: &mut SettingsState, notice: &'static str, sync_autostart: bool) {
    if let Err(err) = st.config.save() {
        error!("failed to save config: {err}");
        return;
    }
    if sync_autostart {
        if let Err(err) = apply_auto_start(st.config.auto_start) {
            error!("failed to sync auto-start registry: {err}");
        }
    }
    (st.on_saved)(st.config.clone());
    st.saved_notice = Some(notice);
    info!(notice, "settings persisted");
}

fn draw_tab_icon(surface: &mut Surface<'_>, tab: SettingsTab, cx: f32, cy: f32, s: f32, c: Rgba) {
    let w = (1.65 * s).max(1.4);
    match tab {
        SettingsTab::System => {
            for (dy, kx) in [(-4.2, -2.5), (0.0, 2.5), (4.2, -1.0)] {
                let y = cy + dy * s;
                surface.draw_line_aa(cx - 7.0 * s, y, cx + 7.0 * s, y, w * 0.9, c);
                surface.fill_circle(cx + kx * s, y, 2.1 * s, c);
            }
        }
        SettingsTab::Capture => {
            let r = 6.5 * s;
            let seg = 3.2 * s;
            // 四角取景框
            surface.draw_line_aa(cx - r, cy - r, cx - r + seg, cy - r, w, c);
            surface.draw_line_aa(cx - r, cy - r, cx - r, cy - r + seg, w, c);
            surface.draw_line_aa(cx + r, cy - r, cx + r - seg, cy - r, w, c);
            surface.draw_line_aa(cx + r, cy - r, cx + r, cy - r + seg, w, c);
            surface.draw_line_aa(cx - r, cy + r, cx - r + seg, cy + r, w, c);
            surface.draw_line_aa(cx - r, cy + r, cx - r, cy + r - seg, w, c);
            surface.draw_line_aa(cx + r, cy + r, cx + r - seg, cy + r, w, c);
            surface.draw_line_aa(cx + r, cy + r, cx + r, cy + r - seg, w, c);
        }
        SettingsTab::Save => {
            surface.draw_line_aa(cx, cy - 6.2 * s, cx, cy + 2.2 * s, w, c);
            surface.draw_line_aa(cx - 3.6 * s, cy - 1.2 * s, cx, cy + 2.4 * s, w, c);
            surface.draw_line_aa(cx + 3.6 * s, cy - 1.2 * s, cx, cy + 2.4 * s, w, c);
            surface.draw_line_aa(cx - 6.0 * s, cy + 3.2 * s, cx - 6.0 * s, cy + 6.0 * s, w, c);
            surface.draw_line_aa(cx - 6.0 * s, cy + 6.0 * s, cx + 6.0 * s, cy + 6.0 * s, w, c);
            surface.draw_line_aa(cx + 6.0 * s, cy + 3.2 * s, cx + 6.0 * s, cy + 6.0 * s, w, c);
        }
        SettingsTab::Ocr => {
            let r = 6.6 * s;
            let seg = 2.8 * s;
            surface.draw_line_aa(cx - r, cy - r, cx - r + seg, cy - r, w * 0.9, c);
            surface.draw_line_aa(cx - r, cy - r, cx - r, cy - r + seg, w * 0.9, c);
            surface.draw_line_aa(cx + r, cy - r, cx + r - seg, cy - r, w * 0.9, c);
            surface.draw_line_aa(cx + r, cy - r, cx + r, cy - r + seg, w * 0.9, c);
            surface.draw_line_aa(cx - r, cy + r, cx - r + seg, cy + r, w * 0.9, c);
            surface.draw_line_aa(cx - r, cy + r, cx - r, cy + r - seg, w * 0.9, c);
            surface.draw_line_aa(cx + r, cy + r, cx + r - seg, cy + r, w * 0.9, c);
            surface.draw_line_aa(cx + r, cy + r, cx + r, cy + r - seg, w * 0.9, c);
            // 中间 A 字轮廓
            surface.draw_line_aa(cx, cy - 3.8 * s, cx - 3.0 * s, cy + 3.6 * s, w, c);
            surface.draw_line_aa(cx, cy - 3.8 * s, cx + 3.0 * s, cy + 3.6 * s, w, c);
            surface.draw_line_aa(
                cx - 1.8 * s,
                cy + 1.2 * s,
                cx + 1.8 * s,
                cy + 1.2 * s,
                w * 0.9,
                c,
            );
        }
        SettingsTab::Shortcuts => {
            let box_r = PhysicalRect::new(
                (cx - 7.0 * s).round() as i32,
                (cy - 5.2 * s).round() as i32,
                (14.0 * s).round() as u32,
                (10.4 * s).round() as u32,
            );
            surface.stroke_rounded_rect(box_r, 2.2 * s, w, c);
            for dx in [-3.5, 0.0, 3.5] {
                surface.fill_circle(cx + dx * s, cy - 1.4 * s, 1.0 * s, c);
            }
            surface.draw_line_aa(
                cx - 3.5 * s,
                cy + 2.2 * s,
                cx + 3.5 * s,
                cy + 2.2 * s,
                w * 0.9,
                c,
            );
        }
        SettingsTab::About => {
            surface.stroke_circle(cx, cy, 6.8 * s, w, c);
            surface.fill_circle(cx, cy - 3.0 * s, 1.1 * s, c);
            surface.draw_line_aa(cx, cy - 0.5 * s, cx, cy + 3.6 * s, w, c);
        }
    }
}

fn render_settings(st: &mut SettingsState, hdc: HDC) {
    let w = st.width;
    let h = st.height;
    if w <= 0 || h <= 0 {
        return;
    }
    let need_bytes = (w as usize) * (h as usize) * 4;
    if st.bgra.len() != need_bytes {
        st.bgra.resize(need_bytes, 0);
    }

    let pt = PanelTheme::for_scale(st.scale);
    let s = pt.scale;
    st.hits.clear();
    let mut texts = Vec::with_capacity(48);

    {
        let mut surface = Surface::new(w as usize, h as usize, &mut st.bgra);

        // 1. 左右两栏底色与分隔线
        let side_w = pt.sidebar_w;
        surface.fill_rect(0, 0, side_w, h, WHITE);
        surface.fill_rect(side_w, 0, w - side_w, h, PANEL_CANVAS_BG);
        surface.fill_rect(side_w, 0, 1, h, TOOLBAR_BORDER);

        // 2. 左侧导航菜单项
        let nav_pad = (12.0 * s).round() as i32;
        let nav_h = (42.0 * s).round() as i32;
        let nav_gap = (6.0 * s).round() as i32;
        let nav_w = (side_w - nav_pad * 2).max(60);
        let mut ny = (16.0 * s).round() as i32;
        for tab in SettingsTab::ALL {
            let rect = PhysicalRect::new(nav_pad, ny, nav_w as u32, nav_h as u32);
            let active = st.tab == tab;
            let hovered = st.hovered == Some(ControlId::Tab(tab));
            if active {
                surface.fill_rounded_rect(rect, 8.0 * s, ACCENT);
            } else if hovered {
                surface.fill_rounded_rect(rect, 8.0 * s, TOOLBAR_HOVER);
            }
            let fg = if active { WHITE } else { TOOLBAR_ICON };
            draw_tab_icon(
                &mut surface,
                tab,
                rect.x as f32 + 22.0 * s,
                rect.y as f32 + rect.height as f32 * 0.5,
                s,
                fg,
            );
            texts.push(TextRun {
                x: rect.x + (40.0 * s).round() as i32,
                y: rect.y,
                width: (nav_w - (48.0 * s).round() as i32).max(40),
                height: nav_h,
                text: tab.label().into(),
                style: if active {
                    TextStyle::UiBodySemibold
                } else {
                    TextStyle::UiBody
                },
                align: TextAlign::Left,
                color: fg,
            });
            st.hits.push(HitItem {
                id: ControlId::Tab(tab),
                rect,
            });
            ny += nav_h + nav_gap;
        }

        // 左下角珊瑚红「恢复所有默认设置」按钮
        let reset_h = (38.0 * s).round() as i32;
        let reset_rect = PhysicalRect::new(
            nav_pad,
            (h - nav_pad - reset_h).max(ny + 8),
            nav_w as u32,
            reset_h as u32,
        );
        draw_modern_button(
            &mut surface,
            reset_rect,
            "恢复所有默认设置",
            ButtonStyle {
                variant: ButtonVariant::Danger,
                hovered: st.hovered == Some(ControlId::ResetDefaults),
                disabled: false,
            },
            pt,
            &mut texts,
        );
        st.hits.push(HitItem {
            id: ControlId::ResetDefaults,
            rect: reset_rect,
        });

        // 3. 右侧内容区（带滚动偏移）
        let content_x = side_w + pt.content_pad;
        let content_w = (w - side_w - pt.content_pad * 2).max(320);
        let mut cy = (22.0 * s).round() as i32 - st.scroll_y;

        // 主分组标题 + 右上角自动保存提示胶囊
        let title_h = (34.0 * s).round() as i32;
        texts.push(TextRun {
            x: content_x,
            y: cy,
            width: content_w / 2,
            height: title_h,
            text: st.tab.label().into(),
            style: TextStyle::UiTitle,
            align: TextAlign::Left,
            color: TOOLBAR_ICON,
        });
        if let Some(notice) = st.saved_notice {
            let nw = (146.0 * s).round() as i32;
            let nh = (26.0 * s).round() as i32;
            let nr = PhysicalRect::new(
                content_x + content_w - nw,
                cy + (title_h - nh) / 2,
                nw as u32,
                nh as u32,
            );
            surface.fill_rounded_rect(nr, nh as f32 * 0.5, SUCCESS_SOFT);
            texts.push(TextRun {
                x: nr.x,
                y: nr.y,
                width: nw,
                height: nh,
                text: format!("✓ {notice}"),
                style: TextStyle::UiCaption,
                align: TextAlign::Center,
                color: SUCCESS_TEXT,
            });
        }
        cy += title_h + (16.0 * s).round() as i32;

        let push_checkbox_row = |surf: &mut Surface<'_>,
                                 texts: &mut Vec<TextRun>,
                                 hits: &mut Vec<HitItem>,
                                 card_x: i32,
                                 row_y: i32,
                                 card_w: i32,
                                 label: &str,
                                 bold: bool,
                                 checked: bool,
                                 id: ControlId,
                                 hovered: Option<ControlId>,
                                 divider_below: bool| {
            let ix = card_x + pt.card_pad_x;
            let row_rect = PhysicalRect::new(
                ix,
                row_y,
                (card_w - pt.card_pad_x * 2) as u32,
                pt.row_h as u32,
            );
            let is_hov = hovered == Some(id);
            draw_modern_checkbox(surf, ix, row_y + pt.row_h / 2, checked, is_hov, pt);
            texts.push(TextRun {
                x: ix + pt.checkbox_sz + (12.0 * s).round() as i32,
                y: row_y,
                width: (card_w - pt.card_pad_x * 2 - pt.checkbox_sz - (16.0 * s).round() as i32)
                    .max(100),
                height: pt.row_h,
                text: label.into(),
                style: if bold {
                    TextStyle::UiBodySemibold
                } else {
                    TextStyle::UiBody
                },
                align: TextAlign::Left,
                color: TOOLBAR_ICON,
            });
            hits.push(HitItem { id, rect: row_rect });
            if divider_below {
                surf.fill_rect(
                    ix,
                    row_y + pt.row_h - 1,
                    card_w - pt.card_pad_x * 2,
                    1,
                    PANEL_DIVIDER,
                );
            }
        };

        let push_dropdown_row = |surf: &mut Surface<'_>,
                                 texts: &mut Vec<TextRun>,
                                 hits: &mut Vec<HitItem>,
                                 card_x: i32,
                                 row_y: i32,
                                 card_w: i32,
                                 label: &str,
                                 val_label: &str,
                                 dd_id: DropdownId,
                                 open_dd: Option<(DropdownId, PhysicalRect)>,
                                 hovered: Option<ControlId>,
                                 divider_below: bool| {
            let ix = card_x + pt.card_pad_x;
            let dd_w = pt.dropdown_w.min((card_w - pt.card_pad_x * 2) / 2);
            let dd_x = card_x + card_w - pt.card_pad_x - dd_w;
            let dd_rect = PhysicalRect::new(
                dd_x,
                row_y + (pt.row_h - pt.dropdown_h) / 2,
                dd_w as u32,
                pt.dropdown_h as u32,
            );
            texts.push(TextRun {
                x: ix,
                y: row_y,
                width: (dd_x - ix - (12.0 * s).round() as i32).max(80),
                height: pt.row_h,
                text: label.into(),
                style: TextStyle::UiBody,
                align: TextAlign::Left,
                color: TOOLBAR_ICON,
            });
            let is_open = open_dd.is_some_and(|(id, _)| id == dd_id);
            let is_hov = hovered == Some(ControlId::Dropdown(dd_id));
            draw_modern_dropdown(surf, dd_rect, val_label, is_open, is_hov, pt, texts);
            hits.push(HitItem {
                id: ControlId::Dropdown(dd_id),
                rect: dd_rect,
            });
            if divider_below {
                surf.fill_rect(
                    ix,
                    row_y + pt.row_h - 1,
                    card_w - pt.card_pad_x * 2,
                    1,
                    PANEL_DIVIDER,
                );
            }
        };

        let push_info_row = |surf: &mut Surface<'_>,
                             texts: &mut Vec<TextRun>,
                             card_x: i32,
                             row_y: i32,
                             card_w: i32,
                             label: &str,
                             value: &str,
                             divider_below: bool| {
            let ix = card_x + pt.card_pad_x;
            let left_w = (180.0 * s).round() as i32;
            texts.push(TextRun {
                x: ix,
                y: row_y,
                width: left_w,
                height: pt.row_h,
                text: label.into(),
                style: TextStyle::UiBody,
                align: TextAlign::Left,
                color: TOOLBAR_ICON,
            });
            texts.push(TextRun {
                x: ix + left_w,
                y: row_y,
                width: (card_w - pt.card_pad_x * 2 - left_w).max(100),
                height: pt.row_h,
                text: value.into(),
                style: TextStyle::UiBody,
                align: TextAlign::LeftEllipsis,
                color: TEXT_HINT,
            });
            if divider_below {
                surf.fill_rect(
                    ix,
                    row_y + pt.row_h - 1,
                    card_w - pt.card_pad_x * 2,
                    1,
                    PANEL_DIVIDER,
                );
            }
        };

        match st.tab {
            SettingsTab::System => {
                let card1_h = pt.card_pad_y * 2 + pt.row_h * 3;
                let card1 = PhysicalRect::new(content_x, cy, content_w as u32, card1_h as u32);
                draw_panel_card(&mut surface, card1, pt);
                let mut ry = cy + pt.card_pad_y;

                push_checkbox_row(
                    &mut surface,
                    &mut texts,
                    &mut st.hits,
                    content_x,
                    ry,
                    content_w,
                    "开机后自动启动 RustPin（当前用户）",
                    true,
                    st.config.auto_start,
                    ControlId::CheckAutoStart,
                    st.hovered,
                    true,
                );
                ry += pt.row_h;

                let limit_label = HISTORY_LIMIT_OPTIONS
                    .iter()
                    .find(|(v, _)| *v == st.config.history_limit)
                    .map(|(_, l)| *l)
                    .unwrap_or("保留 50 条（推荐）");
                push_dropdown_row(
                    &mut surface,
                    &mut texts,
                    &mut st.hits,
                    content_x,
                    ry,
                    content_w,
                    "截图历史保留条数",
                    limit_label,
                    DropdownId::HistoryLimit,
                    st.open_dropdown,
                    st.hovered,
                    true,
                );
                ry += pt.row_h;

                // 打开配置目录行
                let ix = content_x + pt.card_pad_x;
                let btn_w = (144.0 * s).round() as i32;
                let btn_rect = PhysicalRect::new(
                    ix,
                    ry + (pt.row_h - pt.btn_h) / 2,
                    btn_w as u32,
                    pt.btn_h as u32,
                );
                draw_modern_button(
                    &mut surface,
                    btn_rect,
                    "打开配置目录",
                    ButtonStyle {
                        variant: ButtonVariant::Primary,
                        hovered: st.hovered == Some(ControlId::OpenConfigDir),
                        disabled: false,
                    },
                    pt,
                    &mut texts,
                );
                st.hits.push(HitItem {
                    id: ControlId::OpenConfigDir,
                    rect: btn_rect,
                });
                texts.push(TextRun {
                    x: btn_rect.right() + (14.0 * s).round() as i32,
                    y: ry,
                    width: (content_x + content_w
                        - pt.card_pad_x
                        - btn_rect.right()
                        - (16.0 * s).round() as i32)
                        .max(80),
                    height: pt.row_h,
                    text: AppConfig::config_path().to_string_lossy().into_owned(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::LeftEllipsis,
                    color: TEXT_HINT,
                });

                cy += card1_h + (24.0 * s).round() as i32;

                // 第二分区：剪贴板
                texts.push(TextRun {
                    x: content_x,
                    y: cy,
                    width: content_w,
                    height: (30.0 * s).round() as i32,
                    text: "剪贴板与工作流".into(),
                    style: TextStyle::UiTitle,
                    align: TextAlign::Left,
                    color: TOOLBAR_ICON,
                });
                cy += (42.0 * s).round() as i32;

                let card2_h = pt.card_pad_y * 2 + pt.row_h * 2;
                let card2 = PhysicalRect::new(content_x, cy, content_w as u32, card2_h as u32);
                draw_panel_card(&mut surface, card2, pt);
                let mut ry2 = cy + pt.card_pad_y;

                push_checkbox_row(
                    &mut surface,
                    &mut texts,
                    &mut st.hits,
                    content_x,
                    ry2,
                    content_w,
                    "复制或贴图时同步自动保存 PNG 到本地目录",
                    false,
                    st.config.auto_save,
                    ControlId::CheckAutoSave,
                    st.hovered,
                    true,
                );
                ry2 += pt.row_h;
                push_info_row(
                    &mut surface,
                    &mut texts,
                    content_x,
                    ry2,
                    content_w,
                    "剪贴板图像格式",
                    "CF_DIBV5 + PNG 双格式（兼容透明通道与现代应用）",
                    false,
                );
                cy += card2_h;
            }
            SettingsTab::Capture => {
                let card1_h = pt.card_pad_y * 2 + pt.row_h * 3;
                let card1 = PhysicalRect::new(content_x, cy, content_w as u32, card1_h as u32);
                draw_panel_card(&mut surface, card1, pt);
                let mut ry = cy + pt.card_pad_y;

                push_checkbox_row(
                    &mut surface,
                    &mut texts,
                    &mut st.hits,
                    content_x,
                    ry,
                    content_w,
                    "唤起截图时在屏幕角落显示自动避让的全局快捷键提示卡",
                    true,
                    st.config.show_shortcut_guide,
                    ControlId::CheckShowGuide,
                    st.hovered,
                    true,
                );
                ry += pt.row_h;

                let snap_label = SNAP_MODE_OPTIONS
                    .iter()
                    .find(|(v, _)| *v == st.config.default_window_snap)
                    .map(|(_, l)| *l)
                    .unwrap_or("智能最小 UI 元素（推荐）");
                push_dropdown_row(
                    &mut surface,
                    &mut texts,
                    &mut st.hits,
                    content_x,
                    ry,
                    content_w,
                    "默认元素吸附模式",
                    snap_label,
                    DropdownId::SnapMode,
                    st.open_dropdown,
                    st.hovered,
                    true,
                );
                ry += pt.row_h;

                push_info_row(
                    &mut surface,
                    &mut texts,
                    content_x,
                    ry,
                    content_w,
                    "屏幕抓取管线",
                    "DXGI Desktop Duplication + HDR ACES 映射（自动回退 GDI）",
                    false,
                );
                cy += card1_h + (24.0 * s).round() as i32;

                texts.push(TextRun {
                    x: content_x,
                    y: cy,
                    width: content_w,
                    height: (30.0 * s).round() as i32,
                    text: "桌面贴图".into(),
                    style: TextStyle::UiTitle,
                    align: TextAlign::Left,
                    color: TOOLBAR_ICON,
                });
                cy += (42.0 * s).round() as i32;

                let card2_h = pt.card_pad_y * 2 + pt.row_h * 2;
                let card2 = PhysicalRect::new(content_x, cy, content_w as u32, card2_h as u32);
                draw_panel_card(&mut surface, card2, pt);
                let mut ry2 = cy + pt.card_pad_y;
                push_info_row(
                    &mut surface,
                    &mut texts,
                    content_x,
                    ry2,
                    content_w,
                    "双击贴图操作",
                    "快速关闭当前贴图（支持从托盘恢复上次关闭的贴图）",
                    true,
                );
                ry2 += pt.row_h;
                push_info_row(
                    &mut surface,
                    &mut texts,
                    content_x,
                    ry2,
                    content_w,
                    "滚轮与透明度",
                    "滚轮缩放 20%–500% · Ctrl+滚轮调节透明度",
                    false,
                );
                cy += card2_h;
            }
            SettingsTab::Save => {
                let card1_h = pt.card_pad_y * 2 + pt.row_h * 3 + (16.0 * s).round() as i32;
                let card1 = PhysicalRect::new(content_x, cy, content_w as u32, card1_h as u32);
                draw_panel_card(&mut surface, card1, pt);
                let mut ry = cy + pt.card_pad_y;

                push_checkbox_row(
                    &mut surface,
                    &mut texts,
                    &mut st.hits,
                    content_x,
                    ry,
                    content_w,
                    "截图复制或贴图时自动保存 PNG 到下方目录",
                    true,
                    st.config.auto_save,
                    ControlId::CheckAutoSave,
                    st.hovered,
                    true,
                );
                ry += pt.row_h;

                // 默认保存目录输入框 + 打开按钮
                let ix = content_x + pt.card_pad_x;
                let lbl_w = (128.0 * s).round() as i32;
                let open_w = (96.0 * s).round() as i32;
                let gap = (10.0 * s).round() as i32;
                let dir_w = (content_w - pt.card_pad_x * 2 - lbl_w - open_w - gap).max(120);
                texts.push(TextRun {
                    x: ix,
                    y: ry,
                    width: lbl_w,
                    height: pt.row_h,
                    text: "默认保存目录".into(),
                    style: TextStyle::UiBody,
                    align: TextAlign::Left,
                    color: TOOLBAR_ICON,
                });
                let dir_rect = PhysicalRect::new(
                    ix + lbl_w,
                    ry + (pt.row_h - pt.dropdown_h) / 2,
                    dir_w as u32,
                    pt.dropdown_h as u32,
                );
                draw_modern_input(
                    &mut surface,
                    dir_rect,
                    &st.config.save_dir,
                    st.focused_input == Some(InputId::SaveDir),
                    st.hovered == Some(ControlId::Input(InputId::SaveDir)),
                    pt,
                    &mut texts,
                );
                st.hits.push(HitItem {
                    id: ControlId::Input(InputId::SaveDir),
                    rect: dir_rect,
                });
                let open_rect = PhysicalRect::new(
                    dir_rect.right() + gap,
                    ry + (pt.row_h - pt.dropdown_h) / 2,
                    open_w as u32,
                    pt.dropdown_h as u32,
                );
                draw_modern_button(
                    &mut surface,
                    open_rect,
                    "打开目录",
                    ButtonStyle {
                        variant: ButtonVariant::Primary,
                        hovered: st.hovered == Some(ControlId::OpenSaveDir),
                        disabled: false,
                    },
                    pt,
                    &mut texts,
                );
                st.hits.push(HitItem {
                    id: ControlId::OpenSaveDir,
                    rect: open_rect,
                });
                surface.fill_rect(
                    ix,
                    ry + pt.row_h - 1,
                    content_w - pt.card_pad_x * 2,
                    1,
                    PANEL_DIVIDER,
                );
                ry += pt.row_h;

                // 文件名前缀输入框
                texts.push(TextRun {
                    x: ix,
                    y: ry,
                    width: lbl_w,
                    height: pt.row_h,
                    text: "文件名前缀".into(),
                    style: TextStyle::UiBody,
                    align: TextAlign::Left,
                    color: TOOLBAR_ICON,
                });
                let prefix_w = (200.0 * s).round() as i32;
                let prefix_rect = PhysicalRect::new(
                    ix + lbl_w,
                    ry + (pt.row_h - pt.dropdown_h) / 2,
                    prefix_w as u32,
                    pt.dropdown_h as u32,
                );
                draw_modern_input(
                    &mut surface,
                    prefix_rect,
                    &st.config.file_prefix,
                    st.focused_input == Some(InputId::FilePrefix),
                    st.hovered == Some(ControlId::Input(InputId::FilePrefix)),
                    pt,
                    &mut texts,
                );
                st.hits.push(HitItem {
                    id: ControlId::Input(InputId::FilePrefix),
                    rect: prefix_rect,
                });
                texts.push(TextRun {
                    x: prefix_rect.right() + gap,
                    y: ry,
                    width: (content_x + content_w - pt.card_pad_x - prefix_rect.right() - gap)
                        .max(80),
                    height: pt.row_h,
                    text: format!(
                        "示例：{}_1733900000.png（点击输入框编辑，Enter 保存）",
                        st.config.file_prefix
                    ),
                    style: TextStyle::UiCaption,
                    align: TextAlign::LeftEllipsis,
                    color: TEXT_HINT,
                });
                cy += card1_h;
            }
            SettingsTab::Ocr => {
                let card1_h = pt.card_pad_y * 2 + pt.row_h * 3;
                let card1 = PhysicalRect::new(content_x, cy, content_w as u32, card1_h as u32);
                draw_panel_card(&mut surface, card1, pt);
                let mut ry = cy + pt.card_pad_y;

                let ocr_label = OCR_OPTIONS
                    .iter()
                    .find(|(k, _)| *k == st.config.ocr_engine)
                    .map(|(_, l)| *l)
                    .unwrap_or("本地 OCR（默认）");
                push_dropdown_row(
                    &mut surface,
                    &mut texts,
                    &mut st.hits,
                    content_x,
                    ry,
                    content_w,
                    "默认文字识别引擎",
                    ocr_label,
                    DropdownId::OcrEngine,
                    st.open_dropdown,
                    st.hovered,
                    true,
                );
                ry += pt.row_h;

                push_checkbox_row(
                    &mut surface,
                    &mut texts,
                    &mut st.hits,
                    content_x,
                    ry,
                    content_w,
                    "首选引擎未配置或不可用时，自动回退至 Windows 原生 OCR",
                    false,
                    st.config.ocr_fallback_windows,
                    ControlId::CheckOcrFallback,
                    st.hovered,
                    true,
                );
                ry += pt.row_h;

                // 实时引擎就绪状态检测
                let ocr_cfg = st.config.to_ocr_config();
                let engine_ready = create_engine(&ocr_cfg).is_available();
                let is_native_direct = st.config.ocr_engine == "local"
                    && st.config.local_ocr_bridge.trim().is_empty()
                    && rustpin_ocr::LocalOcrEngine::new(ocr_cfg.local.clone())
                        .native_launch_spec()
                        .is_some();
                let ix = content_x + pt.card_pad_x;
                let left_w = (180.0 * s).round() as i32;
                texts.push(TextRun {
                    x: ix,
                    y: ry,
                    width: left_w,
                    height: pt.row_h,
                    text: "当前引擎状态".into(),
                    style: TextStyle::UiBody,
                    align: TextAlign::Left,
                    color: TOOLBAR_ICON,
                });
                let pill_text = if is_native_direct {
                    "● 已就绪（内置直连模式）"
                } else if engine_ready {
                    "● 已就绪（将直接调用此引擎）"
                } else if st.config.ocr_fallback_windows {
                    "○ 待配置（当前会回退 Windows OCR）"
                } else {
                    "○ 待配置（请填写下方参数）"
                };
                let pill_w = (268.0 * s).round() as i32;
                let pill_h = (28.0 * s).round() as i32;
                let pill_rc = PhysicalRect::new(
                    ix + left_w,
                    ry + (pt.row_h - pill_h) / 2,
                    pill_w as u32,
                    pill_h as u32,
                );
                surface.fill_rounded_rect(
                    pill_rc,
                    pill_h as f32 * 0.5,
                    if engine_ready {
                        SUCCESS_SOFT
                    } else {
                        TOOLBAR_HOVER
                    },
                );
                texts.push(TextRun {
                    x: pill_rc.x,
                    y: pill_rc.y,
                    width: pill_w,
                    height: pill_h,
                    text: pill_text.into(),
                    style: TextStyle::UiCaption,
                    align: TextAlign::Center,
                    color: if engine_ready {
                        SUCCESS_TEXT
                    } else {
                        TEXT_HINT
                    },
                });
                cy += card1_h + (22.0 * s).round() as i32;

                // 第二张卡片：当前所选引擎的专属参数配置（支持点击编辑与 Ctrl+V 粘贴）
                texts.push(TextRun {
                    x: content_x,
                    y: cy,
                    width: content_w,
                    height: (30.0 * s).round() as i32,
                    text: "引擎参数配置".into(),
                    style: TextStyle::UiTitle,
                    align: TextAlign::Left,
                    color: TOOLBAR_ICON,
                });
                cy += (40.0 * s).round() as i32;

                let push_input_row = |surf: &mut Surface<'_>,
                                      texts: &mut Vec<TextRun>,
                                      hits: &mut Vec<HitItem>,
                                      row_y: i32,
                                      label: &str,
                                      value: &str,
                                      placeholder: &str,
                                      masked: bool,
                                      inp_id: InputId,
                                      focused: Option<InputId>,
                                      hovered: Option<ControlId>,
                                      divider_below: bool| {
                    let lbl_w = (148.0 * s).round() as i32;
                    let inp_w = (content_w - pt.card_pad_x * 2 - lbl_w).max(160);
                    texts.push(TextRun {
                        x: ix,
                        y: row_y,
                        width: lbl_w,
                        height: pt.row_h,
                        text: label.into(),
                        style: TextStyle::UiBody,
                        align: TextAlign::Left,
                        color: TOOLBAR_ICON,
                    });
                    let inp_rc = PhysicalRect::new(
                        ix + lbl_w,
                        row_y + (pt.row_h - pt.dropdown_h) / 2,
                        inp_w as u32,
                        pt.dropdown_h as u32,
                    );
                    let is_foc = focused == Some(inp_id);
                    let is_hov = hovered == Some(ControlId::Input(inp_id));
                    let display = if value.is_empty() && !is_foc {
                        placeholder.to_string()
                    } else if masked && !is_foc && !value.is_empty() {
                        "•".repeat(value.chars().count().min(20))
                    } else {
                        value.to_string()
                    };
                    draw_modern_input(surf, inp_rc, &display, is_foc, is_hov, pt, texts);
                    if value.is_empty() && !is_foc {
                        if let Some(last) = texts.last_mut() {
                            last.color = TEXT_HINT;
                        }
                    }
                    hits.push(HitItem {
                        id: ControlId::Input(inp_id),
                        rect: inp_rc,
                    });
                    if divider_below {
                        surf.fill_rect(
                            ix,
                            row_y + pt.row_h - 1,
                            content_w - pt.card_pad_x * 2,
                            1,
                            PANEL_DIVIDER,
                        );
                    }
                };

                match st.config.ocr_engine.as_str() {
                    "local" => {
                        let c2_h = pt.card_pad_y * 2 + pt.row_h * 4;
                        draw_panel_card(
                            &mut surface,
                            PhysicalRect::new(content_x, cy, content_w as u32, c2_h as u32),
                            pt,
                        );
                        let mut r2 = cy + pt.card_pad_y;

                        // 一键自动检测按钮行
                        let det_w = (156.0 * s).round() as i32;
                        let det_rc = PhysicalRect::new(
                            ix,
                            r2 + (pt.row_h - pt.btn_h) / 2,
                            det_w as u32,
                            pt.btn_h as u32,
                        );
                        draw_modern_button(
                            &mut surface,
                            det_rc,
                            "自动检测本地路径",
                            ButtonStyle {
                                variant: ButtonVariant::Primary,
                                hovered: st.hovered == Some(ControlId::AutoDetectLocalOcr),
                                disabled: false,
                            },
                            pt,
                            &mut texts,
                        );
                        st.hits.push(HitItem {
                            id: ControlId::AutoDetectLocalOcr,
                            rect: det_rc,
                        });
                        texts.push(TextRun {
                            x: det_rc.right() + (14.0 * s).round() as i32,
                            y: r2,
                            width: (content_x + content_w
                                - pt.card_pad_x
                                - det_rc.right()
                                - (16.0 * s).round() as i32)
                                .max(100),
                            height: pt.row_h,
                            text: "自动扫描本机 OCR 组件、运行库目录与同目录桥接程序".into(),
                            style: TextStyle::UiCaption,
                            align: TextAlign::LeftEllipsis,
                            color: TEXT_HINT,
                        });
                        surface.fill_rect(
                            ix,
                            r2 + pt.row_h - 1,
                            content_w - pt.card_pad_x * 2,
                            1,
                            PANEL_DIVIDER,
                        );
                        r2 += pt.row_h;

                        push_input_row(
                            &mut surface,
                            &mut texts,
                            &mut st.hits,
                            r2,
                            "桥接程序路径",
                            &st.config.local_ocr_bridge,
                            "可选：外部 OCR 桥接 .exe（点击后 Ctrl+V 粘贴）",
                            false,
                            InputId::LocalOcrBridge,
                            st.focused_input,
                            st.hovered,
                            true,
                        );
                        r2 += pt.row_h;
                        push_input_row(
                            &mut surface,
                            &mut texts,
                            &mut st.hits,
                            r2,
                            "OCR 组件路径",
                            &st.config.local_ocr_exe,
                            "必填其一：本地 OCR 可执行文件完整路径",
                            false,
                            InputId::LocalOcrExe,
                            st.focused_input,
                            st.hovered,
                            true,
                        );
                        r2 += pt.row_h;
                        push_input_row(
                            &mut surface,
                            &mut texts,
                            &mut st.hits,
                            r2,
                            "运行库目录",
                            &st.config.local_ocr_dir,
                            "可选：本地客户端 DLL 运行目录",
                            false,
                            InputId::LocalOcrDir,
                            st.focused_input,
                            st.hovered,
                            false,
                        );
                        cy += c2_h;
                    }
                    "pp_ocr" => {
                        let c2_h = pt.card_pad_y * 2 + pt.row_h * 2;
                        draw_panel_card(
                            &mut surface,
                            PhysicalRect::new(content_x, cy, content_w as u32, c2_h as u32),
                            pt,
                        );
                        let mut r2 = cy + pt.card_pad_y;
                        push_input_row(
                            &mut surface,
                            &mut texts,
                            &mut st.hits,
                            r2,
                            "推理子进程路径",
                            &st.config.pp_ocr_worker,
                            "指向 PP-OCR 推理 CLI .exe（点击后 Ctrl+V 粘贴）",
                            false,
                            InputId::PpOcrWorker,
                            st.focused_input,
                            st.hovered,
                            true,
                        );
                        r2 += pt.row_h;
                        push_input_row(
                            &mut surface,
                            &mut texts,
                            &mut st.hits,
                            r2,
                            "模型目录路径",
                            &st.config.pp_ocr_models,
                            "包含 det / rec / dict 模型文件的目录",
                            false,
                            InputId::PpOcrModels,
                            st.focused_input,
                            st.hovered,
                            false,
                        );
                        cy += c2_h;
                    }
                    "ai" => {
                        let c2_h = pt.card_pad_y * 2 + pt.row_h * 3;
                        draw_panel_card(
                            &mut surface,
                            PhysicalRect::new(content_x, cy, content_w as u32, c2_h as u32),
                            pt,
                        );
                        let mut r2 = cy + pt.card_pad_y;
                        push_input_row(
                            &mut surface,
                            &mut texts,
                            &mut st.hits,
                            r2,
                            "API Endpoint",
                            &st.config.ai_ocr_endpoint,
                            "https://api.openai.com/v1/chat/completions",
                            false,
                            InputId::AiOcrEndpoint,
                            st.focused_input,
                            st.hovered,
                            true,
                        );
                        r2 += pt.row_h;
                        push_input_row(
                            &mut surface,
                            &mut texts,
                            &mut st.hits,
                            r2,
                            "视觉模型名称",
                            &st.config.ai_ocr_model,
                            "如 gpt-4o-mini / qwen-vl-max / gemini-2.5-flash",
                            false,
                            InputId::AiOcrModel,
                            st.focused_input,
                            st.hovered,
                            true,
                        );
                        r2 += pt.row_h;
                        push_input_row(
                            &mut surface,
                            &mut texts,
                            &mut st.hits,
                            r2,
                            "API Key",
                            &st.config.ai_ocr_api_key,
                            "点击后按 Ctrl+V 粘贴 API Key（失焦自动隐藏）",
                            true,
                            InputId::AiOcrApiKey,
                            st.focused_input,
                            st.hovered,
                            false,
                        );
                        cy += c2_h;
                    }
                    _ => {
                        let c2_h = pt.card_pad_y * 2 + pt.row_h;
                        draw_panel_card(
                            &mut surface,
                            PhysicalRect::new(content_x, cy, content_w as u32, c2_h as u32),
                            pt,
                        );
                        push_info_row(
                            &mut surface,
                            &mut texts,
                            content_x,
                            cy + pt.card_pad_y,
                            content_w,
                            "零配置开箱即用",
                            "直接调用 Windows 10/11 系统内置离线语言包，无需额外依赖",
                            false,
                        );
                        cy += c2_h;
                    }
                }
            }
            SettingsTab::Shortcuts => {
                let items: [(&str, &str); 10] = [
                    ("F1 / Ctrl+1", "全局唤起截图（冲突自动回退 Alt+A）"),
                    ("W / A / S / D", "逐像素（1px）微调鼠标光标位置"),
                    ("鼠标滚轮", "未框选时切换父/子 UI 吸附；标注时调粗细/圆角"),
                    ("Tab", "切换「窗口内 UI 元素」与「仅顶层窗口」吸附"),
                    ("方向键", "1px 移动选区（Shift 调大小 / Ctrl 10px 步进）"),
                    ("Shift / C", "切换 HEX / RGB 色值格式 / 复制当前像素色值"),
                    ("L / G", "对选区或悬停区域启动长截图 / 区域 GIF 录屏"),
                    ("T", "对当前选区执行 OCR 识别与翻译"),
                    ("Ctrl+T / F3", "将当前选区贴图到桌面置顶显示"),
                    (
                        "Ctrl+S / Enter",
                        "保存为 PNG / 复制到剪贴板（Esc 或右键退出）",
                    ),
                ];
                let row_h = (44.0 * s).round() as i32;
                let card_h = pt.card_pad_y * 2 + row_h * items.len() as i32;
                let card = PhysicalRect::new(content_x, cy, content_w as u32, card_h as u32);
                draw_panel_card(&mut surface, card, pt);
                let mut ry = cy + pt.card_pad_y;
                let ix = content_x + pt.card_pad_x;
                let key_w = (146.0 * s).round() as i32;
                let pill_h = (28.0 * s).round() as i32;
                for (idx, &(k, d)) in items.iter().enumerate() {
                    let pill = PhysicalRect::new(
                        ix,
                        ry + (row_h - pill_h) / 2,
                        key_w as u32,
                        pill_h as u32,
                    );
                    surface.fill_rounded_rect(pill, 6.0 * s, TOOLTIP_KEY_BG);
                    texts.push(TextRun {
                        x: pill.x,
                        y: pill.y,
                        width: key_w,
                        height: pill_h,
                        text: k.into(),
                        style: TextStyle::UiSemibold,
                        align: TextAlign::Center,
                        color: TOOLBAR_ICON,
                    });
                    texts.push(TextRun {
                        x: pill.right() + (16.0 * s).round() as i32,
                        y: ry,
                        width: (content_w - pt.card_pad_x * 2 - key_w - (16.0 * s).round() as i32)
                            .max(100),
                        height: row_h,
                        text: d.into(),
                        style: TextStyle::UiBody,
                        align: TextAlign::LeftEllipsis,
                        color: TOOLBAR_ICON,
                    });
                    if idx + 1 < items.len() {
                        surface.fill_rect(
                            ix,
                            ry + row_h - 1,
                            content_w - pt.card_pad_x * 2,
                            1,
                            PANEL_DIVIDER,
                        );
                    }
                    ry += row_h;
                }
                cy += card_h;
            }
            SettingsTab::About => {
                let card_h = pt.card_pad_y * 2 + pt.row_h * 4;
                let card = PhysicalRect::new(content_x, cy, content_w as u32, card_h as u32);
                draw_panel_card(&mut surface, card, pt);
                let mut ry = cy + pt.card_pad_y;
                push_info_row(
                    &mut surface,
                    &mut texts,
                    content_x,
                    ry,
                    content_w,
                    "软件版本",
                    "RustPin v0.1.0（单文件绿色便携版 · MIT 开源协议）",
                    true,
                );
                ry += pt.row_h;
                push_info_row(
                    &mut surface,
                    &mut texts,
                    content_x,
                    ry,
                    content_w,
                    "核心特性",
                    "多屏混合 DPI · 矢量标注 · 贴图 · 多引擎 OCR · 长截图 · GIF 录屏",
                    true,
                );
                ry += pt.row_h;
                push_info_row(
                    &mut surface,
                    &mut texts,
                    content_x,
                    ry,
                    content_w,
                    "配置文件",
                    &AppConfig::config_path().to_string_lossy(),
                    true,
                );
                ry += pt.row_h;
                let ix = content_x + pt.card_pad_x;
                let btn_w = (144.0 * s).round() as i32;
                let btn_rect = PhysicalRect::new(
                    ix,
                    ry + (pt.row_h - pt.btn_h) / 2,
                    btn_w as u32,
                    pt.btn_h as u32,
                );
                draw_modern_button(
                    &mut surface,
                    btn_rect,
                    "打开数据目录",
                    ButtonStyle {
                        variant: ButtonVariant::Primary,
                        hovered: st.hovered == Some(ControlId::OpenConfigDir),
                        disabled: false,
                    },
                    pt,
                    &mut texts,
                );
                st.hits.push(HitItem {
                    id: ControlId::OpenConfigDir,
                    rect: btn_rect,
                });
                cy += card_h;
            }
        }

        let total_content_h = cy + st.scroll_y + (28.0 * s).round() as i32;
        st.max_scroll = (total_content_h - h).max(0);
        if st.scroll_y > st.max_scroll {
            st.scroll_y = st.max_scroll;
        }
    }

    // 4. 顶层悬浮下拉选项菜单采用第二阶段合成：在底层文本绘制完毕后再覆盖弹窗卡片与选项文本，杜绝文字透出
    let open_dropdown = st.open_dropdown;
    let hovered = st.hovered;
    let history_limit = st.config.history_limit;
    let default_window_snap = st.config.default_window_snap;
    let ocr_engine = st.config.ocr_engine.clone();
    let mut overlay_hits: Vec<HitItem> = Vec::new();

    blit_surface_with_overlay(
        hdc,
        w,
        h,
        &st.bgra,
        &st.fonts,
        &texts,
        |overlay_surface, overlay_texts| {
            let Some((dd_id, anchor)) = open_dropdown else {
                return;
            };
            let (labels, selected_idx): (Vec<&str>, usize) = match dd_id {
                DropdownId::HistoryLimit => (
                    HISTORY_LIMIT_OPTIONS.iter().map(|(_, l)| *l).collect(),
                    HISTORY_LIMIT_OPTIONS
                        .iter()
                        .position(|(v, _)| *v == history_limit)
                        .unwrap_or(1),
                ),
                DropdownId::SnapMode => (
                    SNAP_MODE_OPTIONS.iter().map(|(_, l)| *l).collect(),
                    usize::from(default_window_snap),
                ),
                DropdownId::OcrEngine => (
                    OCR_OPTIONS.iter().map(|(_, l)| *l).collect(),
                    OCR_OPTIONS
                        .iter()
                        .position(|(k, _)| *k == ocr_engine)
                        .unwrap_or(0),
                ),
            };
            let pad = (6.0 * s).round() as i32;
            let row_h = (34.0 * s).round() as i32;
            let pop_h = pad * 2 + row_h * labels.len() as i32;
            let pop_y = if anchor.bottom() + 4 + pop_h <= h - 8 {
                anchor.bottom() + 4
            } else {
                (anchor.y - 4 - pop_h).max(8)
            };
            let pop_rect = PhysicalRect::new(anchor.x, pop_y, anchor.width, pop_h as u32);
            overlay_surface.draw_soft_shadow(pop_rect, 8.0 * s, (3.0 * s).round() as i32);
            overlay_surface.fill_rounded_rect(pop_rect, 8.0 * s, WHITE);
            overlay_surface.stroke_rounded_rect(pop_rect, 8.0 * s, 1.0, TOOLBAR_BORDER);

            for (i, label) in labels.iter().enumerate() {
                let opt_rect = PhysicalRect::new(
                    pop_rect.x + pad,
                    pop_rect.y + pad + i as i32 * row_h,
                    (pop_rect.width as i32 - pad * 2).max(20) as u32,
                    row_h as u32,
                );
                let id = ControlId::DropdownOption(dd_id, i);
                let is_sel = i == selected_idx;
                let is_hov = hovered == Some(id);
                if is_sel {
                    overlay_surface.fill_rounded_rect(opt_rect, 6.0 * s, ACCENT);
                } else if is_hov {
                    overlay_surface.fill_rounded_rect(opt_rect, 6.0 * s, TOOLBAR_HOVER);
                }
                overlay_texts.push(TextRun {
                    x: opt_rect.x + (10.0 * s).round() as i32,
                    y: opt_rect.y,
                    width: (opt_rect.width as i32 - (20.0 * s).round() as i32).max(20),
                    height: row_h,
                    text: (*label).into(),
                    style: if is_sel {
                        TextStyle::UiBodySemibold
                    } else {
                        TextStyle::UiBody
                    },
                    align: TextAlign::LeftEllipsis,
                    color: if is_sel { WHITE } else { TOOLBAR_ICON },
                });
                overlay_hits.push(HitItem { id, rect: opt_rect });
            }
        },
    );

    st.hits.extend(overlay_hits);
}

fn hit_control(hits: &[HitItem], pt: PhysicalPoint) -> Option<ControlId> {
    // 逆序命中，确保悬浮下拉选项优先于下层控件
    hits.iter()
        .rev()
        .find(|h| h.rect.contains(pt))
        .map(|h| h.id)
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
            let s = SETTINGS_WIN
                .with(|slot| slot.borrow().as_ref().map(|st| st.scale))
                .unwrap_or(1.0);
            mmi.ptMinTrackSize.x = (740.0 * s).round() as i32;
            mmi.ptMinTrackSize.y = (520.0 * s).round() as i32;
            LRESULT(0)
        }
        WM_SIZE => {
            let nw = (lparam.0 & 0xFFFF) as i16 as i32;
            let nh = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            SETTINGS_WIN.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    if nw > 0 && nh > 0 {
                        st.width = nw;
                        st.height = nh;
                        st.open_dropdown = None;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            SETTINGS_WIN.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    render_settings(st, hdc);
                }
            });
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let pt = mouse_point(lparam);
            SETTINGS_WIN.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    if !st.tracking {
                        track_mouse_leave(hwnd);
                        st.tracking = true;
                    }
                    let next = hit_control(&st.hits, pt);
                    if next != st.hovered {
                        st.hovered = next;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            SETTINGS_WIN.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    st.tracking = false;
                    if st.hovered.take().is_some() {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let kind = SETTINGS_WIN.with(|slot| {
                slot.borrow().as_ref().map(|st| match st.hovered {
                    Some(ControlId::Input(_)) => CursorKind::IBeam,
                    Some(_) => CursorKind::Hand,
                    None => CursorKind::Arrow,
                })
            });
            if let Some(k) = kind {
                if apply_cursor(k) {
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            SETTINGS_WIN.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    if st.open_dropdown.is_some() {
                        st.open_dropdown = None;
                    }
                    let step = (44.0 * st.scale).round() as i32;
                    let next = (st.scroll_y - delta.signum() * step).clamp(0, st.max_scroll);
                    if next != st.scroll_y {
                        st.scroll_y = next;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let pt = mouse_point(lparam);
            SETTINGS_WIN.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    let hit = st.hits.iter().rev().find(|h| h.rect.contains(pt)).copied();
                    let was_input = st.focused_input;
                    st.focused_input = None;

                    match hit.map(|h| (h.id, h.rect)) {
                        Some((ControlId::DropdownOption(dd_id, idx), _)) => {
                            st.open_dropdown = None;
                            match dd_id {
                                DropdownId::HistoryLimit => {
                                    if let Some(&(v, _)) = HISTORY_LIMIT_OPTIONS.get(idx) {
                                        st.config.history_limit = v;
                                        persist_config(st, "设置已自动保存", false);
                                    }
                                }
                                DropdownId::SnapMode => {
                                    if let Some(&(v, _)) = SNAP_MODE_OPTIONS.get(idx) {
                                        st.config.default_window_snap = v;
                                        persist_config(st, "设置已自动保存", false);
                                    }
                                }
                                DropdownId::OcrEngine => {
                                    if let Some(&(k, _)) = OCR_OPTIONS.get(idx) {
                                        st.config.ocr_engine = k.to_string();
                                        persist_config(st, "OCR 引擎已保存", false);
                                    }
                                }
                            }
                        }
                        Some((ControlId::Dropdown(dd_id), rect)) => {
                            if st.open_dropdown.is_some_and(|(cur, _)| cur == dd_id) {
                                st.open_dropdown = None;
                            } else {
                                st.open_dropdown = Some((dd_id, rect));
                            }
                        }
                        Some((ControlId::Tab(tab), _)) => {
                            st.open_dropdown = None;
                            if st.tab != tab {
                                st.tab = tab;
                                st.scroll_y = 0;
                            }
                        }
                        Some((ControlId::CheckAutoStart, _)) => {
                            st.open_dropdown = None;
                            st.config.auto_start = !st.config.auto_start;
                            persist_config(st, "设置已自动保存", true);
                        }
                        Some((ControlId::CheckAutoSave, _)) => {
                            st.open_dropdown = None;
                            st.config.auto_save = !st.config.auto_save;
                            persist_config(st, "设置已自动保存", false);
                        }
                        Some((ControlId::CheckShowGuide, _)) => {
                            st.open_dropdown = None;
                            st.config.show_shortcut_guide = !st.config.show_shortcut_guide;
                            persist_config(st, "设置已自动保存", false);
                        }
                        Some((ControlId::CheckOcrFallback, _)) => {
                            st.open_dropdown = None;
                            st.config.ocr_fallback_windows = !st.config.ocr_fallback_windows;
                            persist_config(st, "设置已自动保存", false);
                        }
                        Some((ControlId::Input(inp), _)) => {
                            st.open_dropdown = None;
                            st.focused_input = Some(inp);
                        }
                        Some((ControlId::OpenConfigDir, _)) => {
                            st.open_dropdown = None;
                            let dir = AppConfig::app_data_dir();
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = Command::new("explorer").arg(dir).spawn();
                        }
                        Some((ControlId::OpenSaveDir, _)) => {
                            st.open_dropdown = None;
                            let dir = std::path::PathBuf::from(&st.config.save_dir);
                            let _ = std::fs::create_dir_all(&dir);
                            let _ = Command::new("explorer").arg(dir).spawn();
                        }
                        Some((ControlId::AutoDetectLocalOcr, _)) => {
                            st.open_dropdown = None;
                            let detected = detect_local_ocr_paths();
                            let mut found_any = false;
                            if let Some(p) = detected.bridge_exe {
                                st.config.local_ocr_bridge = p.to_string_lossy().into_owned();
                                found_any = true;
                            }
                            if let Some(p) = detected.ocr_exe_path {
                                st.config.local_ocr_exe = p.to_string_lossy().into_owned();
                                found_any = true;
                            }
                            if let Some(p) = detected.runtime_dir {
                                st.config.local_ocr_dir = p.to_string_lossy().into_owned();
                                found_any = true;
                            }
                            if found_any {
                                persist_config(st, "已自动填充检测路径", false);
                            } else {
                                st.saved_notice = Some("未检测到本地组件");
                            }
                        }
                        Some((ControlId::ResetDefaults, _)) => {
                            st.open_dropdown = None;
                            st.config = AppConfig::default();
                            persist_config(st, "已恢复默认设置", true);
                        }
                        None => {
                            st.open_dropdown = None;
                            if was_input.is_some() {
                                persist_config(st, "设置已自动保存", false);
                            }
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl_down = GetKeyState(VK_CONTROL.0 as i32) < 0;
            SETTINGS_WIN.with(|slot| {
                if let Some(st) = slot.borrow_mut().as_mut() {
                    if vk == VK_ESCAPE.0 {
                        st.open_dropdown = None;
                        if st.focused_input.take().is_some() {
                            persist_config(st, "设置已自动保存", false);
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    } else if vk == VK_RETURN.0 && st.focused_input.take().is_some() {
                        persist_config(st, "设置已自动保存", false);
                        let _ = InvalidateRect(hwnd, None, false);
                    } else if vk == b'V' as u16 && ctrl_down {
                        if let Some(inp) = st.focused_input {
                            if let Ok(Some(ClipboardContent::Text(clip))) = read_clipboard_content()
                            {
                                let clean = clip.trim().trim_matches('"');
                                if !clean.is_empty() {
                                    input_field_mut(&mut st.config, inp).push_str(clean);
                                    persist_config(st, "已粘贴并保存", false);
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        }
                    } else if vk == VK_BACK.0 {
                        if let Some(inp) = st.focused_input {
                            input_field_mut(&mut st.config, inp).pop();
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    SETTINGS_WIN.with(|slot| {
                        if let Some(st) = slot.borrow_mut().as_mut() {
                            if let Some(inp) = st.focused_input {
                                if inp == InputId::FilePrefix
                                    && matches!(
                                        ch,
                                        '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                                    )
                                {
                                    return;
                                }
                                input_field_mut(&mut st.config, inp).push(ch);
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    });
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            SETTINGS_WIN.with(|slot| {
                slot.borrow_mut().take();
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
