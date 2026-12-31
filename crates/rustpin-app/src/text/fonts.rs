//! 系统已安装字体枚举、本地化显示名解析与搜索过滤辅助。
//!
//! 跨平台门面先定义统一类型与纯过滤逻辑；当前优先在 Windows 上通过
//! DirectWrite `GetSystemFontCollection` 枚举系统字体（带进程级缓存），
//! 其他平台暂保留空列表占位。

use std::sync::OnceLock;

/// 单个系统字体条目：
/// - `family`：供 DirectWrite / Parley 查找的标准家族名（优先 `en-US`）；
/// - `display`：面向中文界面的显示名称（优先 `zh-CN`，无则回退至 `family`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemFont {
    pub family: String,
    pub display: String,
}

static SYSTEM_FONTS: OnceLock<Vec<SystemFont>> = OnceLock::new();

/// 返回进程级缓存的系统字体列表（首次调用时枚举，后续零开销借用）。
pub fn list_system_fonts() -> &'static [SystemFont] {
    SYSTEM_FONTS.get_or_init(enumerate_system_fonts)
}

/// 根据标准家族名解析界面展示名称；空串表示系统默认字体。
pub fn resolve_font_display(family: &str) -> String {
    let trimmed = family.trim();
    if trimmed.is_empty() {
        return default_font_display();
    }
    list_system_fonts()
        .iter()
        .find(|f| f.family.eq_ignore_ascii_case(trimmed) || f.display.eq_ignore_ascii_case(trimmed))
        .map(|f| f.display.clone())
        .unwrap_or_else(|| trimmed.to_string())
}

/// 返回默认 UI 字体在界面上的显示名。
pub fn default_font_display() -> String {
    let ui = crate::theme::FONT_UI_FAMILY;
    list_system_fonts()
        .iter()
        .find(|f| f.family.eq_ignore_ascii_case(ui) || f.display.eq_ignore_ascii_case(ui))
        .map(|f| f.display.clone())
        .unwrap_or_else(|| "默认字体".to_string())
}

/// 将字体列表归一化排序：包含中文/非 ASCII 显示名的常用字体优先，其次按显示名不区分大小写升序。
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn sort_and_dedup_fonts(mut fonts: Vec<SystemFont>) -> Vec<SystemFont> {
    fonts.sort_by(|a, b| {
        let a_non_ascii = !a.display.is_ascii();
        let b_non_ascii = !b.display.is_ascii();
        b_non_ascii
            .cmp(&a_non_ascii)
            .then_with(|| a.display.to_lowercase().cmp(&b.display.to_lowercase()))
            .then_with(|| a.family.to_lowercase().cmp(&b.family.to_lowercase()))
    });
    fonts.dedup_by(|a, b| a.family.eq_ignore_ascii_case(&b.family));
    fonts
}

#[cfg(target_os = "windows")]
fn enumerate_system_fonts() -> Vec<SystemFont> {
    use windows::Win32::Graphics::DirectWrite::{
        DWriteCreateFactory, IDWriteFactory, IDWriteLocalizedStrings, DWRITE_FACTORY_TYPE_SHARED,
    };

    unsafe fn read_localized_string(names: &IDWriteLocalizedStrings, idx: u32) -> Option<String> {
        let len = names.GetStringLength(idx).ok()? as usize;
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len + 1];
        names.GetString(idx, &mut buf).ok()?;
        let s = String::from_utf16_lossy(&buf[..len]);
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    unsafe fn find_locale(names: &IDWriteLocalizedStrings, locale: &str) -> Option<String> {
        let wide: Vec<u16> = locale.encode_utf16().chain(std::iter::once(0)).collect();
        let mut idx = 0u32;
        let mut exists = windows::Win32::Foundation::BOOL(0);
        names
            .FindLocaleName(windows::core::PCWSTR(wide.as_ptr()), &mut idx, &mut exists)
            .ok()?;
        if exists.as_bool() {
            read_localized_string(names, idx)
        } else {
            None
        }
    }

    let mut out = Vec::new();
    unsafe {
        let Ok(dwrite) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) else {
            return out;
        };
        let mut collection = None;
        if dwrite
            .GetSystemFontCollection(&mut collection, false)
            .is_err()
        {
            return out;
        }
        let Some(collection) = collection else {
            return out;
        };
        let count = collection.GetFontFamilyCount();
        out.reserve(count as usize);
        for i in 0..count {
            let Ok(family) = collection.GetFontFamily(i) else {
                continue;
            };
            let Ok(names) = family.GetFamilyNames() else {
                continue;
            };
            if names.GetCount() == 0 {
                continue;
            }
            let first = read_localized_string(&names, 0);
            let en = find_locale(&names, "en-us").or_else(|| find_locale(&names, "en-US"));
            let zh = find_locale(&names, "zh-cn").or_else(|| find_locale(&names, "zh-CN"));
            let Some(canonical) = en.or_else(|| zh.clone()).or(first) else {
                continue;
            };
            let display = zh.unwrap_or_else(|| canonical.clone());
            out.push(SystemFont {
                family: canonical,
                display,
            });
        }
    }
    sort_and_dedup_fonts(out)
}

#[cfg(not(target_os = "windows"))]
fn enumerate_system_fonts() -> Vec<SystemFont> {
    Vec::new()
}
