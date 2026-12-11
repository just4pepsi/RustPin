use rustpin_core::Rgba;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, DrawTextW, SelectObject, SetBkMode, SetTextColor, BACKGROUND_MODE,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOCLIP, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_NORMAL,
    FW_SEMIBOLD, HDC, HFONT, OUT_DEFAULT_PRECIS, TRANSPARENT,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextStyle {
    UiTitle,
    UiBody,
    UiBodySemibold,
    UiSemibold,
    UiValue,
    UiCaption,
    MonoSemibold,
    MonoRegular,
}

#[derive(Debug, Clone, Copy)]
pub enum TextAlign {
    Left,
    LeftEllipsis,
    Center,
}

#[derive(Debug, Clone)]
pub struct TextRun {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub text: String,
    pub style: TextStyle,
    pub align: TextAlign,
    pub color: Rgba,
}

use crate::theme::{
    FONT_MONO_FAMILY, FONT_SIZE_MONO_REGULAR, FONT_SIZE_MONO_SEMIBOLD, FONT_SIZE_UI_BODY,
    FONT_SIZE_UI_CAPTION, FONT_SIZE_UI_SEMIBOLD, FONT_SIZE_UI_TITLE, FONT_SIZE_UI_VALUE,
    FONT_UI_FAMILY,
};

pub struct FontSet {
    ui_title: HFONT,
    ui_body: HFONT,
    ui_body_semibold: HFONT,
    ui_semibold: HFONT,
    ui_value: HFONT,
    ui_caption: HFONT,
    mono_semibold: HFONT,
    mono_regular: HFONT,
}

impl FontSet {
    pub fn new(scale: f32) -> Self {
        Self {
            ui_title: create_font(
                FONT_UI_FAMILY,
                (FONT_SIZE_UI_TITLE * scale).round() as i32,
                FW_SEMIBOLD.0 as i32,
            ),
            ui_body: create_font(
                FONT_UI_FAMILY,
                (FONT_SIZE_UI_BODY * scale).round() as i32,
                FW_NORMAL.0 as i32,
            ),
            ui_body_semibold: create_font(
                FONT_UI_FAMILY,
                (FONT_SIZE_UI_BODY * scale).round() as i32,
                FW_SEMIBOLD.0 as i32,
            ),
            ui_semibold: create_font(
                FONT_UI_FAMILY,
                (FONT_SIZE_UI_SEMIBOLD * scale).round() as i32,
                FW_SEMIBOLD.0 as i32,
            ),
            ui_value: create_font(
                FONT_UI_FAMILY,
                (FONT_SIZE_UI_VALUE * scale).round() as i32,
                FW_SEMIBOLD.0 as i32,
            ),
            ui_caption: create_font(
                FONT_UI_FAMILY,
                (FONT_SIZE_UI_CAPTION * scale).round() as i32,
                FW_NORMAL.0 as i32,
            ),
            mono_semibold: create_font(
                FONT_MONO_FAMILY,
                (FONT_SIZE_MONO_SEMIBOLD * scale).round() as i32,
                FW_SEMIBOLD.0 as i32,
            ),
            mono_regular: create_font(
                FONT_MONO_FAMILY,
                (FONT_SIZE_MONO_REGULAR * scale).round() as i32,
                FW_NORMAL.0 as i32,
            ),
        }
    }

    pub fn draw_runs(&self, hdc: HDC, runs: &[TextRun]) {
        if runs.is_empty() {
            return;
        }
        unsafe {
            let prev_bk = SetBkMode(hdc, TRANSPARENT);
            let mut orig_font = None;
            let mut current_style: Option<TextStyle> = None;
            let mut current_color: Option<Rgba> = None;
            let mut wide: Vec<u16> = Vec::with_capacity(64);
            for run in runs {
                if current_style != Some(run.style) {
                    let font = match run.style {
                        TextStyle::UiTitle => self.ui_title,
                        TextStyle::UiBody => self.ui_body,
                        TextStyle::UiBodySemibold => self.ui_body_semibold,
                        TextStyle::UiSemibold => self.ui_semibold,
                        TextStyle::UiValue => self.ui_value,
                        TextStyle::UiCaption => self.ui_caption,
                        TextStyle::MonoSemibold => self.mono_semibold,
                        TextStyle::MonoRegular => self.mono_regular,
                    };
                    let prev = SelectObject(hdc, font);
                    if orig_font.is_none() {
                        orig_font = Some(prev);
                    }
                    current_style = Some(run.style);
                }
                if current_color != Some(run.color) {
                    let colorref = COLORREF(
                        (run.color.r as u32)
                            | ((run.color.g as u32) << 8)
                            | ((run.color.b as u32) << 16),
                    );
                    SetTextColor(hdc, colorref);
                    current_color = Some(run.color);
                }

                wide.clear();
                wide.extend(run.text.encode_utf16());
                let mut rect = RECT {
                    left: run.x,
                    top: run.y,
                    right: run.x + run.width,
                    bottom: run.y + run.height,
                };
                let flags = match run.align {
                    TextAlign::Left => DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP,
                    TextAlign::LeftEllipsis => {
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS
                    }
                    TextAlign::Center => DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOCLIP,
                };
                DrawTextW(hdc, &mut wide, &mut rect, flags);
            }
            if let Some(prev) = orig_font {
                SelectObject(hdc, prev);
            }
            SetBkMode(hdc, BACKGROUND_MODE(prev_bk as u32));
        }
    }
}

impl Drop for FontSet {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.ui_title);
            let _ = DeleteObject(self.ui_body);
            let _ = DeleteObject(self.ui_body_semibold);
            let _ = DeleteObject(self.ui_semibold);
            let _ = DeleteObject(self.ui_value);
            let _ = DeleteObject(self.ui_caption);
            let _ = DeleteObject(self.mono_semibold);
            let _ = DeleteObject(self.mono_regular);
        }
    }
}

fn create_font(family: &str, pixel_height: i32, weight: i32) -> HFONT {
    let wide: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        CreateFontW(
            -pixel_height.max(10),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            PCWSTR(wide.as_ptr()),
        )
    }
}
