//! 自动避让快捷键提示卡布局与渲染。

use rustpin_core::{PhysicalPoint, PhysicalRect};

use crate::session::CaptureSession;
use crate::text::{measure_text_width, TextAlign, TextRun, TextStyle};
use crate::theme::{GLASS_BORDER, TEXT_PRIMARY, TOOLBAR_ICON};

use super::super::surface::Surface;
use super::region::expand_rect;

fn compute_shortcut_guide_rect(
    mon_w: i32,
    mon_h: i32,
    cursor_local: PhysicalPoint,
    avoid_rects: &[PhysicalRect],
    panel_w: i32,
    panel_h: i32,
    scale: f32,
) -> Option<PhysicalRect> {
    let margin = (18.0 * scale).round() as i32;
    if panel_w + margin * 2 > mon_w || panel_h + margin * 2 > mon_h {
        return None;
    }

    let cursor_pad = (28.0 * scale).round() as i32;
    let rect_pad = (10.0 * scale).round() as i32;
    let pw = panel_w as u32;
    let ph = panel_h as u32;

    let candidates = [
        // 1. 默认左下角
        PhysicalRect::new(margin, mon_h - margin - panel_h, pw, ph),
        // 2. 光标/选区靠近左下角时自动上移至左上角
        PhysicalRect::new(margin, margin, pw, ph),
        // 3. 左侧均被遮挡时依次回退至右下角、右上角
        PhysicalRect::new(mon_w - margin - panel_w, mon_h - margin - panel_h, pw, ph),
        PhysicalRect::new(mon_w - margin - panel_w, margin, pw, ph),
    ];

    candidates.into_iter().find(|&cand| {
        let cursor_zone = expand_rect(cand, cursor_pad);
        if cursor_zone.contains(cursor_local) {
            return false;
        }
        let rect_zone = expand_rect(cand, rect_pad);
        avoid_rects.iter().all(|r| rect_zone.intersect(r).is_none())
    })
}

pub(in crate::render) struct ShortcutGuideLayout {
    pub(in crate::render) panel_rect: PhysicalRect,
    rows: Vec<(String, &'static str)>,
    pill_widths: Vec<i32>,
    pad_x: i32,
    pad_y: i32,
    row_h: i32,
    row_gap: i32,
    pill_h: i32,
    pill_radius: f32,
    col_gap: i32,
    key_col_w: i32,
    desc_col_w: i32,
}

fn join_pair_labels(a: &str, b: &str) -> String {
    let da = rustpin_platform::format_hotkey_display(a);
    let db = rustpin_platform::format_hotkey_display(b);
    match (da.is_empty(), db.is_empty()) {
        (false, false) => format!("{da} / {db}"),
        (false, true) => da,
        (true, false) => db,
        (true, true) => String::new(),
    }
}

pub(in crate::render) fn compute_shortcut_guide_layout(
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    magnifier_rect: Option<PhysicalRect>,
) -> Option<ShortcutGuideLayout> {
    let tab_desc = if session.snap_window_only {
        "切换检测窗口或元素（仅窗口）"
    } else {
        "切换检测窗口或元素"
    };
    let sc = crate::config::current_system_shortcuts();
    let mut rows: Vec<(String, &'static str)> = Vec::with_capacity(13);
    rows.push(("W / A / S / D".into(), "移动鼠标光标"));
    rows.push(("鼠标滚轮".into(), "选择上层或下层 UI 元素"));
    let snap_lbl = rustpin_platform::format_hotkey_display(&sc.toggle_snap);
    if !snap_lbl.is_empty() {
        rows.push((snap_lbl, tab_desc));
    }
    rows.push((", / .".into(), "查看历史记录"));
    let sel_lbl = join_pair_labels(&sc.restore_selection, &sc.repeat_selection);
    if !sel_lbl.is_empty() {
        rows.push((sel_lbl, "恢复 / 重复上次选区"));
    }
    let ruler_lbl = rustpin_platform::format_hotkey_display(&sc.ruler);
    if !ruler_lbl.is_empty() {
        rows.push((ruler_lbl, "开关屏幕像素标尺"));
    }
    let cursor_lbl = rustpin_platform::format_hotkey_display(&sc.toggle_cursor);
    if !cursor_lbl.is_empty() {
        rows.push((cursor_lbl, "显隐鼠标光标"));
    }
    let color_lbl = rustpin_platform::format_hotkey_display(&sc.copy_color);
    let color_pair = if color_lbl.is_empty() {
        "Shift".to_string()
    } else {
        format!("Shift / {color_lbl}")
    };
    rows.push((color_pair, "切换色值格式 / 复制色值"));
    rows.push(("方向键".into(), "微调选区（Shift 调大小）"));
    let all_lbl = rustpin_platform::format_hotkey_display(&sc.select_all);
    if !all_lbl.is_empty() {
        rows.push((all_lbl, "全屏选中"));
    }
    let lg_lbl = join_pair_labels(&sc.long_screenshot, &sc.record_selection);
    if !lg_lbl.is_empty() {
        rows.push((lg_lbl, "长截图 / 录制视频"));
    }
    let copy_lbl = rustpin_platform::format_hotkey_display(&sc.copy);
    if !copy_lbl.is_empty() {
        rows.push((copy_lbl, "复制"));
    }
    let ocr_trans_lbl = join_pair_labels(&sc.ocr, &sc.translate);
    if !ocr_trans_lbl.is_empty() {
        rows.push((ocr_trans_lbl, "识别文字 / 翻译"));
    }
    let pin_hk = crate::config::current_pin_hotkey();
    let pin_lbl = rustpin_platform::format_hotkey_display(&pin_hk);
    if !pin_lbl.is_empty() {
        rows.push((pin_lbl, "贴图"));
    }
    rows.push(("Esc / 右键".into(), "取消选区或退出"));

    let pad_x = (16.0 * scale).round() as i32;
    let pad_y = (14.0 * scale).round() as i32;
    let row_h = (25.0 * scale).round() as i32;
    let row_gap = (8.0 * scale).round() as i32;
    let pill_h = (23.0 * scale).round() as i32;
    let pill_pad_x = (9.0 * scale).round() as i32;
    let pill_min_w = (26.0 * scale).round() as i32;
    let pill_radius = 6.0 * scale;
    let col_gap = (12.0 * scale).round() as i32;

    let mut pill_widths = vec![0i32; rows.len()];
    let mut key_col_w = 0i32;
    let mut desc_col_w = 0i32;
    for (i, (key, desc)) in rows.iter().enumerate() {
        let kw = (measure_text_width(key, TextStyle::UiSemibold, scale).ceil() as i32
            + pill_pad_x * 2)
            .max(pill_min_w);
        let dw = measure_text_width(desc, TextStyle::UiRegular, scale).ceil() as i32
            + (6.0 * scale).round() as i32;
        pill_widths[i] = kw;
        key_col_w = key_col_w.max(kw);
        desc_col_w = desc_col_w.max(dw);
    }

    let panel_w = pad_x * 2 + key_col_w + col_gap + desc_col_w;
    let panel_h = pad_y * 2 + rows.len() as i32 * row_h + (rows.len() as i32 - 1) * row_gap;

    let mut avoid = Vec::with_capacity(3);
    if let Some(sel) = session.selection.and_then(|s| s.intersect(&mb)) {
        avoid.push(PhysicalRect::new(
            sel.x - mb.x,
            sel.y - mb.y,
            sel.width,
            sel.height,
        ));
    }
    if let Some(bar) = session
        .toolbar_layout()
        .and_then(|l| l.bar_rect.intersect(&mb))
    {
        avoid.push(PhysicalRect::new(
            bar.x - mb.x,
            bar.y - mb.y,
            bar.width,
            bar.height,
        ));
    }
    if let Some(mag) = magnifier_rect {
        avoid.push(mag);
    }

    let cursor_local = PhysicalPoint::new(session.cursor.x - mb.x, session.cursor.y - mb.y);
    let panel_rect = compute_shortcut_guide_rect(
        mb.width as i32,
        mb.height as i32,
        cursor_local,
        &avoid,
        panel_w,
        panel_h,
        scale,
    )?;

    Some(ShortcutGuideLayout {
        panel_rect,
        rows,
        pill_widths,
        pad_x,
        pad_y,
        row_h,
        row_gap,
        pill_h,
        pill_radius,
        col_gap,
        key_col_w,
        desc_col_w,
    })
}

pub(in crate::render) fn draw_shortcut_guide(
    surface: &mut Surface<'_>,
    session: &CaptureSession,
    mb: PhysicalRect,
    scale: f32,
    magnifier_rect: Option<PhysicalRect>,
    texts: &mut Vec<TextRun>,
) {
    if let Some(gl) = compute_shortcut_guide_layout(session, mb, scale, magnifier_rect) {
        draw_shortcut_guide_with_layout(surface, &gl, scale, texts);
    }
}

pub(in crate::render) fn draw_shortcut_guide_with_layout(
    surface: &mut Surface<'_>,
    gl: &ShortcutGuideLayout,
    scale: f32,
    texts: &mut Vec<TextRun>,
) {
    let panel_rect = gl.panel_rect;
    let radius = 12.0 * scale;
    let card_bg = crate::theme::GLASS_BG;
    let keycap_bg = crate::theme::PANEL_CANVAS_BG;

    surface.draw_soft_shadow(panel_rect, radius, (4.0 * scale).round() as i32);
    surface.fill_rounded_rect(panel_rect, radius, card_bg);
    surface.stroke_rounded_rect(panel_rect, radius, 1.0, GLASS_BORDER);

    let key_col_right = panel_rect.x + gl.pad_x + gl.key_col_w;
    let desc_x = key_col_right + gl.col_gap;
    let mut y = panel_rect.y + gl.pad_y;

    for (i, (key, desc)) in gl.rows.iter().enumerate() {
        let kw = gl.pill_widths[i];
        let pill_rect = PhysicalRect::new(
            key_col_right - kw,
            y + (gl.row_h - gl.pill_h) / 2,
            kw as u32,
            gl.pill_h as u32,
        );
        surface.fill_rounded_rect(pill_rect, gl.pill_radius, keycap_bg);

        texts.push(TextRun {
            x: pill_rect.x,
            y: pill_rect.y,
            width: kw,
            height: gl.pill_h,
            text: key.clone(),
            style: TextStyle::UiSemibold,
            align: TextAlign::Center,
            color: TOOLBAR_ICON,
        });
        texts.push(TextRun {
            x: desc_x,
            y,
            width: gl.desc_col_w,
            height: gl.row_h,
            text: (*desc).into(),
            style: TextStyle::UiRegular,
            align: TextAlign::Left,
            color: TEXT_PRIMARY,
        });
        y += gl.row_h + gl.row_gap;
    }
}
