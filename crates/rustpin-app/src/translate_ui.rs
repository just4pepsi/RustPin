use std::sync::Once;

use rustpin_core::CapturedFrame;
use rustpin_ocr::{
    auto_target_lang, FreeWebTranslator, OcrConfig, OcrManager, TranslateRequest, Translator,
};
use rustpin_platform::{write_text_to_clipboard, PlatformError};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetSysColorBrush, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    COLOR_WINDOW, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, HFONT,
    OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW, LoadCursorW,
    PostMessageW, RegisterClassW, SendMessageW, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    CS_HREDRAW, CS_VREDRAW, ES_AUTOVSCROLL, ES_MULTILINE, ES_READONLY, GWLP_USERDATA, HMENU,
    IDC_ARROW, SW_SHOW, WM_COMMAND, WM_NCDESTROY, WM_SETFONT, WM_USER, WNDCLASSW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_EX_TOPMOST, WS_OVERLAPPED, WS_SYSMENU, WS_VISIBLE, WS_VSCROLL,
};

const WM_TRANSLATE_DONE: u32 = WM_USER + 41;
const ID_BTN_COPY_TRANSLATED: usize = 101;
const ID_BTN_COPY_SOURCE: usize = 102;
const ID_BTN_CLOSE: usize = 103;

static REGISTER_CLASS: Once = Once::new();

struct TranslateWinState {
    source_edit: HWND,
    translated_edit: HWND,
    source_text: String,
    translated_text: String,
    font: HFONT,
}

struct TranslatePayload {
    source: String,
    translated: String,
}

pub fn spawn_translate_window(frame: CapturedFrame) -> Result<(), PlatformError> {
    let hinstance = unsafe { GetModuleHandleW(None)? };
    let class_name = w!("RustPin.TranslateWindow");

    REGISTER_CLASS.call_once(|| unsafe {
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(translate_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });

    let win_w = 500;
    let win_h = 420;
    let x = (frame.bounds.x + 20).max(40);
    let y = (frame.bounds.y + 20).max(40);

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            class_name,
            w!("RustPin 翻译结果"),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            x,
            y,
            win_w,
            win_h,
            None,
            None,
            hinstance,
            None,
        )?
    };

    let font = unsafe {
        CreateFontW(
            -15,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.0 as u32,
            OUT_DEFAULT_PRECIS.0 as u32,
            CLIP_DEFAULT_PRECIS.0 as u32,
            CLEARTYPE_QUALITY.0 as u32,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Segoe UI"),
        )
    };

    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let cw = (rc.right - rc.left).max(400);
    let ch = (rc.bottom - rc.top).max(320);
    let pad = 14;
    let label_h = 22;
    let btn_h = 32;
    let edit_h = ((ch - pad * 4 - label_h * 2 - btn_h - 8) / 2).max(90);

    let edit_style = WS_CHILD
        | WS_VISIBLE
        | WS_BORDER
        | WS_VSCROLL
        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
            (ES_MULTILINE | ES_AUTOVSCROLL | ES_READONLY) as u32,
        );

    let (source_edit, translated_edit) = unsafe {
        let lbl1 = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("识别原文（可选中复制）"),
            WS_CHILD | WS_VISIBLE,
            pad,
            pad,
            cw - pad * 2,
            label_h,
            hwnd,
            None,
            hinstance,
            None,
        )?;
        let ed1 = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!("正在识别文字..."),
            edit_style,
            pad,
            pad + label_h,
            cw - pad * 2,
            edit_h,
            hwnd,
            None,
            hinstance,
            None,
        )?;

        let y2 = pad + label_h + edit_h + 10;
        let lbl2 = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!("翻译结果（可选中复制）"),
            WS_CHILD | WS_VISIBLE,
            pad,
            y2,
            cw - pad * 2,
            label_h,
            hwnd,
            None,
            hinstance,
            None,
        )?;
        let ed2 = CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            w!("等待翻译..."),
            edit_style,
            pad,
            y2 + label_h,
            cw - pad * 2,
            edit_h,
            hwnd,
            None,
            hinstance,
            None,
        )?;

        let by = y2 + label_h + edit_h + 12;
        let btn_w = 104;
        let b1 = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("复制译文"),
            WS_CHILD | WS_VISIBLE,
            pad,
            by,
            btn_w,
            btn_h,
            hwnd,
            HMENU(ID_BTN_COPY_TRANSLATED as *mut _),
            hinstance,
            None,
        )?;
        let b2 = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("复制原文"),
            WS_CHILD | WS_VISIBLE,
            pad + btn_w + 10,
            by,
            btn_w,
            btn_h,
            hwnd,
            HMENU(ID_BTN_COPY_SOURCE as *mut _),
            hinstance,
            None,
        )?;
        let b3 = CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("关闭"),
            WS_CHILD | WS_VISIBLE,
            cw - pad - 80,
            by,
            80,
            btn_h,
            hwnd,
            HMENU(ID_BTN_CLOSE as *mut _),
            hinstance,
            None,
        )?;

        for ctrl in [lbl1, ed1, lbl2, ed2, b1, b2, b3] {
            SendMessageW(ctrl, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
        }

        (ed1, ed2)
    };

    let state = Box::new(TranslateWinState {
        source_edit,
        translated_edit,
        source_text: String::new(),
        translated_text: String::new(),
        font,
    });
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
    }

    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let ocr = OcrManager::new(OcrConfig::default());
        let (source, translated) = match ocr.recognize(&frame) {
            Ok(res) => {
                let text = res.full_text();
                if text.trim().is_empty() {
                    (
                        "未在选区内识别到文字。".to_string(),
                        "请尝试放大选区或选择更清晰的文字区域。".to_string(),
                    )
                } else {
                    let target = auto_target_lang(&text);
                    let translator = FreeWebTranslator;
                    let tr = match translator.translate(&TranslateRequest {
                        text: text.clone(),
                        source_lang: "auto".into(),
                        target_lang: target.into(),
                    }) {
                        Ok(t) => t,
                        Err(e) => format!("翻译失败：{e}"),
                    };
                    (text, tr)
                }
            }
            Err(e) => (format!("OCR 识别失败：{e}"), String::new()),
        };

        let payload = Box::into_raw(Box::new(TranslatePayload { source, translated }));
        unsafe {
            let _ = PostMessageW(
                HWND(hwnd_raw as *mut _),
                WM_TRANSLATE_DONE,
                WPARAM(0),
                LPARAM(payload as isize),
            );
        }
    });

    Ok(())
}

unsafe extern "system" fn translate_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TranslateWinState;

    match msg {
        WM_TRANSLATE_DONE => {
            if lparam.0 != 0 {
                let payload = Box::from_raw(lparam.0 as *mut TranslatePayload);
                if !ptr.is_null() {
                    let state = &mut *ptr;
                    state.source_text = payload.source;
                    state.translated_text = payload.translated;
                    let src_w = HSTRING::from(to_crlf(&state.source_text));
                    let tr_w = HSTRING::from(to_crlf(&state.translated_text));
                    let _ = SetWindowTextW(state.source_edit, &src_w);
                    let _ = SetWindowTextW(state.translated_edit, &tr_w);
                }
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            if !ptr.is_null() {
                let state = &*ptr;
                match wparam.0 & 0xFFFF {
                    ID_BTN_COPY_TRANSLATED => {
                        if !state.translated_text.is_empty() {
                            let _ = write_text_to_clipboard(&state.translated_text);
                        }
                    }
                    ID_BTN_COPY_SOURCE => {
                        if !state.source_text.is_empty() {
                            let _ = write_text_to_clipboard(&state.source_text);
                        }
                    }
                    ID_BTN_CLOSE => {
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if !ptr.is_null() {
                let state = Box::from_raw(ptr);
                let _ = DeleteObject(state.font);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn to_crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}
