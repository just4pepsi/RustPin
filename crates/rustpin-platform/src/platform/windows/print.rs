//! Win32 GDI 打印：直接把自顶向下 32 位 BGRA 帧送到打印机，零外部依赖。

use std::mem::size_of;

use rustpin_core::CapturedFrame;
use windows::Win32::Foundation::{GlobalFree, HWND};
use windows::Win32::Graphics::Gdi::{
    DeleteDC, GetDeviceCaps, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    HDC, HORZRES, LOGPIXELSX, LOGPIXELSY, PHYSICALHEIGHT, PHYSICALOFFSETX, PHYSICALOFFSETY,
    PHYSICALWIDTH, SRCCOPY, VERTRES,
};
use windows::Win32::Storage::Xps::{EndDoc, EndPage, StartDocW, StartPage, DOCINFOW};
use windows::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, PrintDlgW, COMMON_DLG_ERRORS, PD_ALLPAGES, PD_RETURNDC, PRINTDLGW,
};

use crate::error::PlatformError;

/// 弹出系统打印对话框，将 `frame` 等比缩放居中打印到所选打印机。
///
/// 返回 `Ok(())` 表示已提交打印任务；`Ok(false)` 表示用户取消。
pub fn print_frame_with_dialog(owner: HWND, frame: &CapturedFrame) -> Result<bool, PlatformError> {
    if frame.width() == 0 || frame.height() == 0 {
        return Err(PlatformError::Native("empty frame".into()));
    }

    let mut pd = PRINTDLGW {
        lStructSize: size_of::<PRINTDLGW>() as u32,
        hwndOwner: owner,
        Flags: PD_RETURNDC | PD_ALLPAGES,
        ..Default::default()
    };

    // PrintDlgW 必须在 COM STA 线程上调用，与保存对话框保持一致的初始化策略。
    let hr = unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
    };
    let should_uninit = hr.is_ok();
    if hr.is_err() && hr != windows::Win32::Foundation::RPC_E_CHANGED_MODE {
        return Err(PlatformError::Native(format!(
            "CoInitializeEx failed: {hr}"
        )));
    }

    let result = (|| -> Result<bool, PlatformError> {
        if !unsafe { PrintDlgW(&mut pd) }.as_bool() {
            let err = unsafe { CommDlgExtendedError() };
            if err == COMMON_DLG_ERRORS(0) {
                return Ok(false);
            }
            return Err(PlatformError::Native(format!(
                "PrintDlgW error: {:#x}",
                err.0
            )));
        }
        if pd.hDC.0.is_null() {
            return Err(PlatformError::Native("PrintDlgW returned null DC".into()));
        }
        let printer_dc = HDC(pd.hDC.0);
        let outcome = print_to_dc(printer_dc, frame);
        let _ = unsafe { DeleteDC(printer_dc) };
        outcome.map(|()| true)
    })();

    if !pd.hDevMode.0.is_null() {
        let _ = unsafe { GlobalFree(pd.hDevMode) };
    }
    if !pd.hDevNames.0.is_null() {
        let _ = unsafe { GlobalFree(pd.hDevNames) };
    }
    if should_uninit {
        unsafe { windows::Win32::System::Com::CoUninitialize() };
    }
    result
}

fn print_to_dc(hdc: HDC, frame: &CapturedFrame) -> Result<(), PlatformError> {
    let physical_w = unsafe { GetDeviceCaps(hdc, PHYSICALWIDTH) };
    let physical_h = unsafe { GetDeviceCaps(hdc, PHYSICALHEIGHT) };
    let offset_x = unsafe { GetDeviceCaps(hdc, PHYSICALOFFSETX) };
    let offset_y = unsafe { GetDeviceCaps(hdc, PHYSICALOFFSETY) };
    let horz_res = unsafe { GetDeviceCaps(hdc, HORZRES) };
    let vert_res = unsafe { GetDeviceCaps(hdc, VERTRES) };
    let dpi_x = unsafe { GetDeviceCaps(hdc, LOGPIXELSX) }.max(1);
    let dpi_y = unsafe { GetDeviceCaps(hdc, LOGPIXELSY) }.max(1);

    // 优先使用物理页尺寸与不可打印边距；部分虚拟打印机不报 PHYSICAL*，回退到 HORZRES/VERTRES。
    let page_w = if physical_w > 0 { physical_w } else { horz_res };
    let page_h = if physical_h > 0 { physical_h } else { vert_res };
    let margin_x = offset_x.max(0);
    let margin_y = offset_y.max(0);
    let avail_w = (page_w - 2 * margin_x).max(1);
    let avail_h = (page_h - 2 * margin_y).max(1);

    // 目标像素按打印机 DPI 与屏幕 96 DPI 的比例换算，尽量保持截图打印出来接近所见尺寸，
    // 同时不超过可打印区域。
    let native_w = (frame.width() as f64 * dpi_x as f64 / 96.0).round() as i32;
    let native_h = (frame.height() as f64 * dpi_y as f64 / 96.0).round() as i32;
    let scale = (avail_w as f64 / native_w.max(1) as f64)
        .min(avail_h as f64 / native_h.max(1) as f64)
        .min(1.0);
    let dst_w = (native_w as f64 * scale).round() as i32;
    let dst_h = (native_h as f64 * scale).round() as i32;
    let dst_x = margin_x + (avail_w - dst_w) / 2;
    let dst_y = margin_y + (avail_h - dst_h) / 2;

    let doc_name: Vec<u16> = "RustPin 截图\0".encode_utf16().collect();
    let doc = DOCINFOW {
        cbSize: size_of::<DOCINFOW>() as i32,
        lpszDocName: windows::core::PCWSTR(doc_name.as_ptr()),
        ..Default::default()
    };

    if unsafe { StartDocW(hdc, &doc) } <= 0 {
        return Err(PlatformError::Native("StartDocW failed".into()));
    }
    if unsafe { StartPage(hdc) } <= 0 {
        unsafe { EndDoc(hdc) };
        return Err(PlatformError::Native("StartPage failed".into()));
    }

    let bmi_header = BITMAPINFOHEADER {
        biSize: size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: frame.width() as i32,
        // 负值表示自顶向下 DIB，与 CapturedFrame.bgra 布局一致。
        biHeight: -(frame.height() as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: frame.bgra.len() as u32,
        ..Default::default()
    };
    let bmi = BITMAPINFO {
        bmiHeader: bmi_header,
        bmiColors: [Default::default()],
    };
    let drawn = unsafe {
        StretchDIBits(
            hdc,
            dst_x,
            dst_y,
            dst_w,
            dst_h,
            0,
            0,
            frame.width() as i32,
            frame.height() as i32,
            Some(frame.bgra.as_ptr().cast()),
            &bmi,
            DIB_RGB_COLORS,
            SRCCOPY,
        )
    };
    let page_ok = unsafe { EndPage(hdc) } > 0;
    let doc_ok = unsafe { EndDoc(hdc) } > 0;
    if drawn <= 0 || !page_ok || !doc_ok {
        // GDI_ERROR (-1) 或页面提交失败
        return Err(PlatformError::Native(format!(
            "print failed: StretchDIBits={drawn}, EndPage={page_ok}, EndDoc={doc_ok}"
        )));
    }
    Ok(())
}
