//! Slint 窗口调色板、工具栏规格同步、渲染后端预检与 Windows 标题栏深浅色/应用图标辅助。

use std::sync::OnceLock;

use slint::{Color, ComponentHandle};
#[cfg(target_os = "windows")]
use tracing::warn;
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;

use super::{Palette, ToolbarSpec, SLINT_CTX};
#[cfg(target_os = "windows")]
use crate::settings_ui::hosts::pin::native_hwnd;
use crate::theme;

static RENDERER_SUMMARY: OnceLock<String> = OnceLock::new();

fn set_renderer_summary(summary: String) {
    let _ = RENDERER_SUMMARY.set(summary);
}

/// 返回当前 Slint 渲染后端摘要（供「关于」页面一键复制排查信息）。
pub(in crate::settings_ui) fn active_renderer_summary() -> &'static str {
    RENDERER_SUMMARY.get().map_or("未知", String::as_str)
}

/// 初始化并选择 Slint 渲染后端。
///
/// 在 Windows 上先预检本机 WGL / OpenGL 3.0+ 与 FemtoVG 必需扩展；
/// 若处于 Win10 旧显卡驱动、基础显示适配器、虚拟机或远程桌面等 OpenGL 不可用/不完整环境，
/// 自动切换至 `software` 渲染器，避免打开设置、OCR 或贴图窗口时因 OpenGL 上下文失败而闪退。
pub(in crate::settings_ui) fn select_slint_backend() {
    if let Some(forced) = std::env::var_os("SLINT_BACKEND") {
        set_renderer_summary(format!("SLINT_BACKEND={}", forced.to_string_lossy()));
        let _ = slint::BackendSelector::new().select();
        return;
    }

    #[cfg(target_os = "windows")]
    {
        match probe_femtovg_opengl_support() {
            Ok(info) => set_renderer_summary(format!("FemtoVG ({info})")),
            Err(reason) => {
                warn!("OpenGL/FemtoVG 预检未通过（{reason}），自动切换至 Slint 软件渲染器");
                if let Err(err) = slint::BackendSelector::new()
                    .renderer_name("software".into())
                    .select()
                {
                    warn!("切换 Slint 软件渲染器失败，回退默认后端: {err}");
                    set_renderer_summary(format!("默认后端（software 回退失败: {err}）"));
                    let _ = slint::BackendSelector::new().select();
                } else {
                    set_renderer_summary(format!("software（已回退: {reason}）"));
                }
                return;
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    set_renderer_summary("默认后端".into());

    let _ = slint::BackendSelector::new().select();
}

#[cfg(any(target_os = "windows", test))]
fn validate_opengl_strings(version: Option<&str>, renderer: Option<&str>) -> Result<(), String> {
    if let Some(rend) = renderer {
        let lower = rend.to_ascii_lowercase();
        if lower.contains("gdi generic") {
            return Err(format!("检测到系统软件回退驱动: {rend}"));
        }
    }

    let Some(ver) = version.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err("无法读取 GL_VERSION".into());
    };
    let token = ver.split_whitespace().next().unwrap_or("");
    let mut parts = token.split('.');
    let major = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .ok_or_else(|| format!("无法解析 OpenGL 版本号: {ver}"))?;
    let minor = parts
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);

    // FemtoVG 依赖现代 OpenGL（着色器/VAO/FBO），Win10 上 1.x/2.x 旧驱动极易在建窗或首帧绘制时失败退出。
    if major < 3 {
        return Err(format!(
            "OpenGL 版本过低 ({major}.{minor}，需要 >= 3.0): {ver}"
        ));
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn is_valid_gl_proc(addr: usize) -> bool {
    !matches!(addr, 0 | 1 | 2 | 3 | usize::MAX)
}

#[cfg(target_os = "windows")]
fn probe_femtovg_opengl_support() -> Result<String, String> {
    use std::ffi::{c_char, CStr};
    use std::mem::size_of;

    use windows::core::{s, w, PCSTR};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{GetDC, ReleaseDC, HDC};
    use windows::Win32::Graphics::OpenGL::{
        glGetString, wglCreateContext, wglDeleteContext, wglGetCurrentContext, wglGetCurrentDC,
        wglGetProcAddress, wglMakeCurrent, ChoosePixelFormat, SetPixelFormat, GL_RENDERER,
        GL_VERSION, HGLRC, PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW, PFD_MAIN_PLANE,
        PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA, PIXELFORMATDESCRIPTOR,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, UnregisterClassW, CS_OWNDC,
        WINDOW_EX_STYLE, WNDCLASSW, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_OVERLAPPED,
    };

    unsafe extern "system" fn probe_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    struct ProbeWindowGuard {
        hwnd: HWND,
        hdc: HDC,
        hglrc: HGLRC,
        prev_dc: HDC,
        prev_ctx: HGLRC,
        class_registered: bool,
    }

    impl Drop for ProbeWindowGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.hglrc.is_invalid() {
                    let _ = wglMakeCurrent(self.prev_dc, self.prev_ctx);
                    let _ = wglDeleteContext(self.hglrc);
                }
                if !self.hdc.is_invalid() && !self.hwnd.is_invalid() {
                    let _ = ReleaseDC(self.hwnd, self.hdc);
                }
                if !self.hwnd.is_invalid() {
                    let _ = DestroyWindow(self.hwnd);
                }
                if self.class_registered {
                    let _ = UnregisterClassW(w!("RustPinOpenGLProbe"), None);
                }
            }
        }
    }

    unsafe {
        let class_name = w!("RustPinOpenGLProbe");
        let wc = WNDCLASSW {
            style: CS_OWNDC,
            lpfnWndProc: Some(probe_wnd_proc),
            lpszClassName: class_name,
            ..Default::default()
        };
        let atom = RegisterClassW(&wc);
        let mut guard = ProbeWindowGuard {
            hwnd: HWND::default(),
            hdc: HDC::default(),
            hglrc: HGLRC::default(),
            prev_dc: wglGetCurrentDC(),
            prev_ctx: wglGetCurrentContext(),
            class_registered: atom != 0,
        };

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            w!(""),
            WS_OVERLAPPED | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )
        .map_err(|e| format!("创建 OpenGL 预检窗口失败: {e}"))?;
        guard.hwnd = hwnd;

        let hdc = GetDC(hwnd);
        if hdc.is_invalid() {
            return Err("获取预检窗口 DC 失败".into());
        }
        guard.hdc = hdc;

        let pfd = PIXELFORMATDESCRIPTOR {
            nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
            nVersion: 1,
            dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
            iPixelType: PFD_TYPE_RGBA,
            cColorBits: 32,
            cAlphaBits: 8,
            cDepthBits: 24,
            cStencilBits: 8,
            iLayerType: PFD_MAIN_PLANE.0 as u8,
            ..Default::default()
        };
        let pf = ChoosePixelFormat(hdc, &pfd);
        if pf == 0 {
            return Err("ChoosePixelFormat 返回 0".into());
        }
        SetPixelFormat(hdc, pf, &pfd).map_err(|e| format!("SetPixelFormat 失败: {e}"))?;

        let hglrc = wglCreateContext(hdc).map_err(|e| format!("wglCreateContext 失败: {e}"))?;
        guard.hglrc = hglrc;

        wglMakeCurrent(hdc, hglrc).map_err(|e| format!("wglMakeCurrent 失败: {e}"))?;

        let ver_ptr = glGetString(GL_VERSION);
        let rend_ptr = glGetString(GL_RENDERER);
        let version = (!ver_ptr.is_null()).then(|| {
            CStr::from_ptr(ver_ptr as *const c_char)
                .to_string_lossy()
                .into_owned()
        });
        let renderer = (!rend_ptr.is_null()).then(|| {
            CStr::from_ptr(rend_ptr as *const c_char)
                .to_string_lossy()
                .into_owned()
        });

        validate_opengl_strings(version.as_deref(), renderer.as_deref())?;

        const REQUIRED_PROCS: &[(&str, PCSTR)] = &[
            ("glCreateShader", s!("glCreateShader")),
            ("glCreateProgram", s!("glCreateProgram")),
            ("glGenVertexArrays", s!("glGenVertexArrays")),
            ("glGenFramebuffers", s!("glGenFramebuffers")),
            ("glBindFramebuffer", s!("glBindFramebuffer")),
            ("glActiveTexture", s!("glActiveTexture")),
        ];
        for (name, proc_name) in REQUIRED_PROCS {
            let addr = wglGetProcAddress(*proc_name).map_or(0, |f| f as usize);
            if !is_valid_gl_proc(addr) {
                return Err(format!("缺少 FemtoVG 必需 OpenGL 入口点: {name}"));
            }
        }

        let ver_text = version.as_deref().unwrap_or("未知").trim().to_string();
        let rend_text = renderer.as_deref().unwrap_or("未知").trim().to_string();
        Ok(format!("OpenGL {ver_text} / {rend_text}"))
    }
}

#[inline]
fn rgba_to_slint(c: rustpin_core::Rgba) -> Color {
    Color::from_argb_u8(c.a, c.r, c.g, c.b)
}

/// 同步更新单个原生窗口的标题栏/任务栏图标。
pub(in crate::settings_ui) fn apply_window_app_icon(win: &slint::Window, icon_spec: &str) -> bool {
    #[cfg(target_os = "windows")]
    if let Some(raw) = native_hwnd(win) {
        crate::app_icon::apply_window_icon_by_hwnd(raw, icon_spec);
        return true;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (win, icon_spec);
    }
    false
}

/// 在 `winit` 于 `about_to_wait` 完成建窗/显示并写入默认 `Window.icon` 后，
/// 补刷设置中心原生标题栏深浅色与当前配置的应用图标（覆盖首次打开与关闭后再次打开）。
pub(in crate::settings_ui) fn schedule_apply_settings_window_chrome(attempt: u8) {
    let delay_ms = if attempt == 0 { 1 } else { 16 };
    slint::Timer::single_shot(std::time::Duration::from_millis(delay_ms), move || {
        let target = SLINT_CTX.with(|slot| {
            let borrow = slot.borrow();
            let ctx = borrow.as_ref()?;
            if !ctx.settings_visible {
                return None;
            }
            let w = ctx.win.as_ref()?.upgrade()?;
            let cfg = ctx.state.borrow();
            let dark = crate::settings_ui::settings::settings_helpers::config_prefers_dark(&cfg);
            Some((w, cfg.app_icon.clone(), dark))
        });
        let Some((w, icon_spec, dark)) = target else {
            return;
        };
        apply_window_dark_titlebar(w.window(), dark);
        let applied = apply_window_app_icon(w.window(), &icon_spec);
        if !applied && attempt < 10 {
            schedule_apply_settings_window_chrome(attempt + 1);
        }
    });
}

/// 同步更新所有已创建的带标题栏窗口（设置中心、翻译、快捷翻译、剪贴板弹窗、录屏结果）的图标。
pub(in crate::settings_ui) fn refresh_all_window_icons_on_slint_thread(icon_spec: &str) {
    SLINT_CTX.with(|slot| {
        let borrow = slot.borrow();
        let Some(ctx) = borrow.as_ref() else {
            return;
        };
        if let Some(w) = ctx.win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        if let Some(w) = ctx.quick_translate_win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        if let Some(w) = ctx.clipboard_popup_win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        if let Some(w) = ctx.record_result_win.as_ref().and_then(|wk| wk.upgrade()) {
            apply_window_app_icon(w.window(), icon_spec);
        }
        for entry in ctx.translate_wins.values() {
            if let Some(w) = entry.win.upgrade() {
                apply_window_app_icon(w.window(), icon_spec);
            }
        }
    });
}

/// 同步 Windows 原生标题栏深浅色（DWM `DWMWA_USE_IMMERSIVE_DARK_MODE`），消除深色模式下白标题栏割裂感。
pub(in crate::settings_ui) fn apply_window_dark_titlebar(win: &slint::Window, dark: bool) {
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows::Win32::Foundation::BOOL;
        use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};

        let Some(raw) = native_hwnd(win) else {
            return;
        };
        let hwnd = HWND(raw as *mut c_void);
        let value = BOOL::from(dark);
        unsafe {
            // Windows 10 2004+ 与 Windows 11 使用属性 20，旧版 Windows 10 1903/1909 回退至 19
            if DwmSetWindowAttribute(
                hwnd,
                DWMWINDOWATTRIBUTE(20),
                (&value as *const BOOL).cast::<c_void>(),
                size_of::<BOOL>() as u32,
            )
            .is_err()
            {
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWINDOWATTRIBUTE(19),
                    (&value as *const BOOL).cast::<c_void>(),
                    size_of::<BOOL>() as u32,
                );
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (win, dark);
    }
}

/// 将 Rust 全局 `theme::slint_palette()` 同步至任意 Slint 窗口的 `Palette` 全局对象。
pub(in crate::settings_ui) fn sync_palette(pal: &Palette<'_>) {
    let t = theme::slint_palette();
    pal.set_dark(t.is_dark);
    pal.set_bg_window(rgba_to_slint(t.bg_window));
    pal.set_bg_sidebar(rgba_to_slint(t.bg_sidebar));
    pal.set_bg_card(rgba_to_slint(t.bg_card));
    pal.set_bg_toolbar(rgba_to_slint(t.bg_toolbar));
    pal.set_bg_row_subtle(rgba_to_slint(t.bg_row_subtle));
    pal.set_bg_tag(rgba_to_slint(t.bg_tag));
    pal.set_bg_tag_blue(rgba_to_slint(t.bg_tag_blue));
    pal.set_bg_nav_active(rgba_to_slint(t.bg_nav_active));
    pal.set_bg_nav_hover(rgba_to_slint(t.bg_nav_hover));
    pal.set_bg_btn(rgba_to_slint(t.bg_btn));
    pal.set_bg_btn_hover(rgba_to_slint(t.bg_btn_hover));
    pal.set_bg_plain_hover(rgba_to_slint(t.bg_plain_hover));
    pal.set_bg_tooltip(rgba_to_slint(t.bg_tooltip));
    pal.set_bg_input(rgba_to_slint(t.bg_input));
    pal.set_border(rgba_to_slint(t.border));
    pal.set_border_control(rgba_to_slint(t.border_control));
    pal.set_text_primary(rgba_to_slint(t.text_primary));
    pal.set_text_secondary(rgba_to_slint(t.text_secondary));
    pal.set_text_muted(rgba_to_slint(t.text_muted));
    pal.set_text_accent(rgba_to_slint(t.text_accent));
    pal.set_accent(rgba_to_slint(t.accent));
    pal.set_accent_hover(rgba_to_slint(t.accent_hover));
}

/// 将 Rust `theme::ToolbarTheme::for_logical_ui()` 同步至任意 Slint 窗口的 `ToolbarSpec`。
pub(in crate::settings_ui) fn sync_toolbar_spec(spec: &ToolbarSpec<'_>) {
    let t = theme::ToolbarTheme::for_logical_ui();
    spec.set_icon_size(t.icon_size);
    spec.set_btn_size(t.btn_size as f32);
    spec.set_pad_x(t.pad_x as f32);
    spec.set_pad_y(t.pad_y as f32);
    spec.set_gap(t.gap as f32);
    spec.set_grip_w(t.grip_w as f32);
    spec.set_bar_h(t.bar_h as f32);
    spec.set_bar_radius(t.bar_radius);
    spec.set_btn_radius(t.btn_radius);
    spec.set_chip_h(t.chip_h as f32);
}

#[cfg(test)]
mod tests {
    use super::validate_opengl_strings;

    #[test]
    fn accepts_modern_hardware_opengl_and_rejects_legacy_or_gdi_generic() {
        assert!(validate_opengl_strings(
            Some("4.6.0 NVIDIA 560.94"),
            Some("NVIDIA GeForce RTX 4060/PCIe/SSE2")
        )
        .is_ok());
        assert!(validate_opengl_strings(
            Some("3.3.0 - Build 27.20.100.8681"),
            Some("Intel(R) UHD Graphics 630")
        )
        .is_ok());
        assert!(validate_opengl_strings(Some("1.1.0"), Some("GDI Generic")).is_err());
        assert!(validate_opengl_strings(Some("4.6.0"), Some("Microsoft GDI Generic")).is_err());
        assert!(validate_opengl_strings(Some("2.1.0"), Some("Legacy GPU")).is_err());
        assert!(validate_opengl_strings(None, Some("Unknown")).is_err());
    }
}
