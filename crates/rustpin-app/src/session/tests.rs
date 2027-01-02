//! CaptureSession 状态机单元测试。

use super::*;
use rustpin_core::Rgba;

fn dummy_demo_session() -> CaptureSession {
    let bounds = PhysicalRect::new(0, 0, 1920, 1080);
    let bgra = vec![0x33u8; 1920 * 1080 * 4];
    let frame = CapturedFrame::new(bounds, bgra).unwrap();
    let monitor = MonitorInfo {
        id: 0,
        name: "PRIMARY".into(),
        bounds,
        dpi: 96,
        is_primary: true,
    };
    let mut session = CaptureSession::new(
        frame,
        vec![monitor],
        Vec::new(),
        PhysicalPoint::new(100, 100),
    );
    session.demo_canvas_mode = true;
    session.selection = Some(bounds);
    session.canvas.active_tool = Some(ToolKind::Pen);
    session
}

#[test]
fn demo_canvas_places_toolbar_at_top_center_and_hides_region_frame() {
    let session = dummy_demo_session();
    assert!(session.region_frame().is_none());
    let bar = session.toolbar_layout().expect("demo toolbar present");
    assert!(bar.bar_rect.y < 60, "toolbar should sit at top of monitor");
    let center_x = bar.bar_rect.x + bar.bar_rect.width as i32 / 2;
    assert!(
        (center_x - 960).abs() <= 2,
        "toolbar should be horizontally centered"
    );
}

#[test]
fn demo_canvas_whiteboard_toggles_background_and_restores_desktop() {
    let mut session = dummy_demo_session();
    assert!(!session.whiteboard_mode);
    assert_eq!(&session.snapshot.bgra[0..4], &[0x33, 0x33, 0x33, 0x33]);

    session.toggle_whiteboard();
    assert!(session.whiteboard_mode);
    assert_eq!(session.demo_bg_epoch, 1);
    assert_eq!(&session.snapshot.bgra[0..4], &[0xFF, 0xFF, 0xFF, 0xFF]);

    session.toggle_whiteboard();
    assert!(!session.whiteboard_mode);
    assert_eq!(session.demo_bg_epoch, 2);
    assert_eq!(&session.snapshot.bgra[0..4], &[0x33, 0x33, 0x33, 0x33]);
}

#[test]
fn record_annot_mode_anchors_style_bar_to_external_bar_and_keeps_selection_on_exit() {
    let bounds = PhysicalRect::new(0, 0, 1920, 1080);
    let sel = PhysicalRect::new(200, 200, 1280, 720);
    let frame = CapturedFrame {
        bounds,
        bgra: Vec::new(),
    };
    let monitor = MonitorInfo {
        id: 0,
        name: "PRIMARY".into(),
        bounds,
        dpi: 96,
        is_primary: true,
    };
    let mut session = CaptureSession::new(
        frame,
        vec![monitor],
        Vec::new(),
        PhysicalPoint::new(400, 400),
    );
    session.record_annot_mode = true;
    session.selection = Some(sel);
    session.canvas.active_tool = Some(ToolKind::Pen);

    assert!(session.region_frame().is_none());
    // 录屏标注按钮已融合进一体双排录屏控制条，不再渲染独立顶部标注工具栏。
    assert!(session.toolbar_layout().is_none());
    assert!(session.style_bar_layout().is_none());

    // 开启样式条后应紧贴一体录屏控制条下方居中锚定。
    let ext_bar = PhysicalRect::new(620, 930, 460, 84);
    session.external_bar_rect = Some(ext_bar);
    session.record_show_style_bar = true;
    let sb = session
        .style_bar_layout()
        .expect("record style bar anchored to external bar");
    assert!(
        sb.bar_rect.y >= ext_bar.bottom() || sb.bar_rect.bottom() <= ext_bar.y,
        "style bar should not overlap external record bar"
    );

    // 先取消激活工具，再右键退出标注态，但仍保留选区与已画标注。
    assert_eq!(session.on_right_click(), None);
    assert!(session.canvas.active_tool.is_none());
    assert_eq!(session.on_right_click(), Some(CaptureOutcome::Cancelled));
    assert_eq!(session.selection, Some(sel));
}

#[test]
fn text_box_auto_wraps_at_selection_edge_and_supports_enter_newline() {
    let mut session = dummy_demo_session();
    session.selection = Some(PhysicalRect::new(100, 100, 320, 300));
    session.canvas.select_tool(ToolKind::Text);
    session.canvas.text_size = 28;

    // 单击选区右侧附近创建文本框，可用宽度受选区右边界约束。
    session.on_left_down(PhysicalPoint::new(260, 160));
    session.on_left_up(PhysicalPoint::new(260, 160));
    let (max_width, initial_box) = {
        let edit_init = session
            .canvas
            .editing_text
            .as_ref()
            .expect("text edit opened");
        assert!(!edit_init.fixed_width);
        assert!(edit_init.max_width <= 160);
        (edit_init.max_width, edit_init.box_rect())
    };

    // 连续输入长文本，超出框选右边界后自动换行并增高，同时宽度不越界。
    for ch in "这是一段很长很长的自动换行测试文本ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars()
    {
        assert!(session.canvas.push_text_char(ch));
    }
    let wrapped_box = session.canvas.editing_text.as_ref().unwrap().box_rect();
    assert!(
        wrapped_box.width <= max_width,
        "wrapped box width {} exceeded max_width {}",
        wrapped_box.width,
        max_width
    );
    assert!(
        wrapped_box.height > initial_box.height + 20,
        "expected wrapped text box height {} > initial {}",
        wrapped_box.height,
        initial_box.height
    );

    // Enter 插入手动换行而非直接提交。
    let before_nl = wrapped_box.height;
    assert!(session.canvas.push_text_char('\n'));
    assert!(session.canvas.editing_text.is_some());
    let after_nl = session
        .canvas
        .editing_text
        .as_ref()
        .unwrap()
        .box_rect()
        .height;
    assert!(after_nl > before_nl);

    // 提交后虚线编辑框消失，仅保留文字图元。
    session.canvas.commit_text();
    assert!(session.canvas.active_text_box().is_none());
    assert_eq!(session.canvas.items.len(), 1);
}

#[test]
fn mode_scoped_secondary_editing_isolates_text_arrow_and_shape() {
    let mut session = dummy_demo_session();
    session.selection = Some(PhysicalRect::new(0, 0, 1200, 800));

    // 1. 放一个矩形、两个箭头、两个文本框。
    session.canvas.select_tool(ToolKind::Shape);
    session.on_left_down(PhysicalPoint::new(50, 50));
    session.on_mouse_move(PhysicalPoint::new(200, 180));
    session.on_left_up(PhysicalPoint::new(200, 180));

    session.canvas.select_tool(ToolKind::Arrow);
    session.on_left_down(PhysicalPoint::new(300, 100));
    session.on_mouse_move(PhysicalPoint::new(500, 100));
    session.on_left_up(PhysicalPoint::new(500, 100));
    assert_eq!(session.drag, DragMode::Idle);

    session.on_left_down(PhysicalPoint::new(300, 220));
    session.on_mouse_move(PhysicalPoint::new(500, 220));
    session.on_left_up(PhysicalPoint::new(500, 220));
    assert_eq!(session.drag, DragMode::Idle);

    session.canvas.select_tool(ToolKind::Text);
    session.canvas.text_size = 26;
    session.canvas.text_bold = false;
    session.canvas.text_italic = false;
    session
        .canvas
        .begin_text_box(PhysicalPoint::new(600, 100), 260, true);
    for ch in "第一行文字\n第二行文字".chars() {
        session.canvas.push_text_char(ch);
    }
    session.canvas.commit_text();

    // 2. 文本模式下点击矩形与箭头，不能选中或移动它们；点击文本框可以选中并拖动二次编辑。
    let shape_before = match &session.canvas.items[0] {
        crate::canvas::Annotation::Shape { rect, .. } => *rect,
        _ => panic!("expected shape"),
    };
    session.on_left_down(PhysicalPoint::new(50, 100));
    session.on_mouse_move(PhysicalPoint::new(100, 150));
    session.on_left_up(PhysicalPoint::new(100, 150));
    // 刚刚拖拽新建了空文本框，先提交（空文本丢弃）。
    session.canvas.commit_text();
    let shape_after = match &session.canvas.items[0] {
        crate::canvas::Annotation::Shape { rect, .. } => *rect,
        _ => panic!("expected shape"),
    };
    assert_eq!(shape_before, shape_after, "Text mode must not move shapes");

    // 点击已有文本框内部 -> 选中并拖动二次编辑。
    session.on_left_down(PhysicalPoint::new(640, 120));
    assert!(matches!(session.drag, DragMode::MovingText { .. }));
    session.on_mouse_move(PhysicalPoint::new(690, 170));
    session.on_left_up(PhysicalPoint::new(690, 170));
    assert_eq!(session.drag, DragMode::Idle);
    let edited = session
        .canvas
        .editing_text
        .as_ref()
        .expect("text selected for re-edit");
    assert_eq!(edited.pos, PhysicalPoint::new(650, 150));

    // 切换粗体/斜体作用于整个文本框（且不偏移坐标），提交后持久化回原图元。
    session.canvas.toggle_text_bold();
    session.canvas.toggle_text_italic();
    let edited_styled = session.canvas.editing_text.as_ref().unwrap();
    assert!(edited_styled.bold && edited_styled.italic);
    assert_eq!(edited_styled.pos, PhysicalPoint::new(650, 150));
    session.canvas.commit_text();
    match &session.canvas.items[3] {
        crate::canvas::Annotation::Text {
            pos,
            bold,
            italic,
            text,
            ..
        } => {
            assert_eq!(*pos, PhysicalPoint::new(650, 150));
            assert!(*bold && *italic);
            assert_eq!(text, "第一行文字\n第二行文字");
        }
        _ => panic!("expected updated text annotation"),
    }

    // 3. 箭头模式下点击第一支箭头可重新选中并拖动，点击文本框不会拖动文本框。
    session.canvas.select_tool(ToolKind::Arrow);
    session.on_left_down(PhysicalPoint::new(400, 100));
    assert!(matches!(session.drag, DragMode::MovingArrow { .. }));
    session.on_mouse_move(PhysicalPoint::new(420, 130));
    session.on_left_up(PhysicalPoint::new(420, 130));
    assert_eq!(
        session.drag,
        DragMode::Idle,
        "mouse up must return drag to Idle"
    );
    match &session.canvas.items[1] {
        crate::canvas::Annotation::Arrow { start, end, .. } => {
            assert_eq!(*start, PhysicalPoint::new(320, 130));
            assert_eq!(*end, PhysicalPoint::new(520, 130));
        }
        _ => panic!("expected moved arrow"),
    }

    // 4. 校验粗体/斜体/描边样式按钮提示文案已配置。
    assert_eq!(StyleWidget::TextBold.tooltip_label(), Some("加粗"));
    assert_eq!(StyleWidget::TextItalic.tooltip_label(), Some("斜体"));
    assert_eq!(StyleWidget::TextOutline.tooltip_label(), Some("文字描边"));
}

#[test]
fn text_bold_and_italic_render_distinctly_for_entire_box() {
    fn render_text_ink(bold: bool, italic: bool) -> (f64, f64, f64) {
        let mut canvas = AnnotationCanvas::default();
        canvas.items.push(crate::canvas::Annotation::Text {
            pos: PhysicalPoint::new(20, 20),
            max_width: 300,
            fixed_width: true,
            text: "测试文字\nAbc123".into(),
            color: Rgba::new(0x00, 0x00, 0x00, 0xFF),
            font_size: 36,
            font_family: String::new(),
            bold,
            italic,
            outline: false,
        });
        let (w, h) = (360usize, 180usize);
        let mut bgra = vec![0xFFu8; w * h * 4];
        canvas.render_onto(&mut bgra, w, h, PhysicalPoint::new(0, 0), None, None);
        let mut total_ink = 0.0f64;
        let mut top_sum_x = 0.0f64;
        let mut top_w = 0.0f64;
        let mut bot_sum_x = 0.0f64;
        let mut bot_w = 0.0f64;
        for y in 0..h {
            for x in 0..w {
                let ink = (255.0 - bgra[(y * w + x) * 4] as f64) / 255.0;
                if ink > 0.05 {
                    total_ink += ink;
                    // 取第一行文字上下半部计算质心横向偏移，验证斜体向右倾斜。
                    if (26..42).contains(&y) {
                        top_sum_x += x as f64 * ink;
                        top_w += ink;
                    } else if (48..64).contains(&y) {
                        bot_sum_x += x as f64 * ink;
                        bot_w += ink;
                    }
                }
            }
        }
        let top_cx = if top_w > 0.0 { top_sum_x / top_w } else { 0.0 };
        let bot_cx = if bot_w > 0.0 { bot_sum_x / bot_w } else { 0.0 };
        (total_ink, top_cx, bot_cx)
    }

    let (norm_ink, norm_top, norm_bot) = render_text_ink(false, false);
    let (bold_ink, _, _) = render_text_ink(true, false);
    let (_, ital_top, ital_bot) = render_text_ink(false, true);

    assert!(
        bold_ink > norm_ink * 1.15,
        "bold ink ({bold_ink:.1}) should be visibly heavier than normal ({norm_ink:.1})"
    );
    let norm_slant = norm_top - norm_bot;
    let ital_slant = ital_top - ital_bot;
    assert!(
            ital_slant > norm_slant + 2.0,
            "italic top-vs-bottom x shift ({ital_slant:.2}) should lean right vs normal ({norm_slant:.2})"
        );

    // 同时验证 Parley + Swash 软件光栅化路径的粗体与斜体。
    let (m_norm, _, _, _, _) = crate::text::rasterize_text_mask_wrapped(
        "测试Abc",
        36,
        "",
        false,
        false,
        Some(280.0),
        false,
    )
    .unwrap();
    let (m_bold, _, _, _, _) = crate::text::rasterize_text_mask_wrapped(
        "测试Abc",
        36,
        "",
        true,
        false,
        Some(280.0),
        false,
    )
    .unwrap();
    let (m_ital, iw, ih, _, _) = crate::text::rasterize_text_mask_wrapped(
        "测试Abc",
        36,
        "",
        false,
        true,
        Some(280.0),
        false,
    )
    .unwrap();
    let sum_norm: u64 = m_norm.iter().map(|&v| v as u64).sum();
    let sum_bold: u64 = m_bold.iter().map(|&v| v as u64).sum();
    assert!(
        sum_bold > sum_norm * 115 / 100,
        "Parley bold ink ({sum_bold}) should exceed normal ({sum_norm})"
    );
    assert!(
        iw > 0 && ih > 0 && m_ital != m_norm,
        "Parley italic mask should differ from normal"
    );
}

#[test]
fn font_picker_search_and_navigation_behave_like_combo_box() {
    use crate::text::SystemFont;
    let fonts = vec![
        SystemFont {
            family: "Microsoft YaHei".into(),
            display: "微软雅黑".into(),
        },
        SystemFont {
            family: "SimSun".into(),
            display: "宋体".into(),
        },
        SystemFont {
            family: "Consolas".into(),
            display: "Consolas".into(),
        },
        SystemFont {
            family: "Arial".into(),
            display: "Arial".into(),
        },
    ];

    let mut picker = FontPickerState::open("SimSun");
    assert!(picker.select_all);
    // 初始全选态展示完整列表（含首项「默认字体」）。
    let initial = picker.items_from(&fonts);
    assert_eq!(initial.len(), 5);

    // 首次输入中文关键字立即替换原选区并过滤。
    assert!(picker.push_char('雅'));
    assert!(!picker.select_all);
    let zh = picker.items_from(&fonts);
    assert!(zh.iter().any(|(fam, _)| fam == "Microsoft YaHei"));
    assert!(!zh.iter().any(|(fam, _)| fam == "SimSun"));

    // 退格后按英文家族名忽略大小写匹配。
    assert!(picker.backspace());
    assert!(picker.paste_text("cons"));
    let en = picker.items_from(&fonts);
    assert_eq!(en, vec![("Consolas".to_string(), "Consolas".to_string())]);

    // 方向键与滚动边界钳位。
    picker.select_all_query();
    assert!(picker.backspace());
    let all = picker.items_from(&fonts);
    assert_eq!(all.len(), 5);
    assert!(picker.move_highlight(2, all.len()));
    assert_eq!(picker.highlight_idx, 2);
    assert!(!picker.move_highlight(-10, all.len()) || picker.highlight_idx == 0);
    assert_eq!(picker.highlight_idx, 0);

    // 滚动条几何与拖拽线性映射校验。
    let pop = PhysicalRect::new(100, 100, 236, 264);
    assert!(font_list_scrollbar_rects(pop, 1.0, 0, 5, FONT_LIST_MAX_VISIBLE).is_none());
    let (track, thumb) =
        font_list_scrollbar_rects(pop, 1.0, 0, 40, FONT_LIST_MAX_VISIBLE).expect("scrollbar rects");
    assert!(track.width >= 12 && thumb.height >= 18);
    assert_eq!(thumb.y, track.y);
    // 验证列表行宽与右侧滚动条保留明确间距，不发生重叠。
    let layout = crate::session::font_list_popup_layout(
        PhysicalRect::new(100, 100, 144, 30),
        PhysicalRect::new(0, 0, 1280, 800),
        1.0,
        &picker,
    );
    let (pop_track, pop_thumb) = crate::session::font_list_scrollbar_rects(
        layout.rect,
        layout.scale,
        layout.scroll_offset,
        layout.total_count,
        layout.max_visible,
    )
    .expect("popup scrollbar rects");
    let first_row = layout.items[0].3;
    assert!(
        first_row.right() < pop_thumb.x && first_row.right() <= pop_track.x + 2,
        "row right ({}) should stay clear of scrollbar thumb x ({})",
        first_row.right(),
        pop_thumb.x
    );
    assert!(picker.set_scroll_from_y(
        track.bottom(),
        track.y,
        track.height as i32,
        thumb.height as i32,
        0,
        40,
    ));
    assert_eq!(picker.scroll_offset, 40 - FONT_LIST_MAX_VISIBLE);
    assert!(picker.set_scroll_from_y(
        track.y,
        track.y,
        track.height as i32,
        thumb.height as i32,
        0,
        40,
    ));
    assert_eq!(picker.scroll_offset, 0);
}

#[test]
fn text_font_dropdown_sits_next_to_bold_and_updates_active_text() {
    let mut session = dummy_demo_session();
    session.demo_canvas_mode = false;
    session.selection = Some(PhysicalRect::new(100, 100, 600, 400));
    session.canvas.select_tool(ToolKind::Text);

    // 字体下拉框应紧邻加粗按钮左侧。
    let bar = session.style_bar_layout().expect("text style bar");
    let font_pos = bar
        .items
        .iter()
        .position(|it| it.widget == StyleWidget::FontFamilyBtn)
        .expect("font dropdown in text style bar");
    let bold_pos = bar
        .items
        .iter()
        .position(|it| it.widget == StyleWidget::TextBold)
        .expect("bold toggle in text style bar");
    assert_eq!(font_pos + 1, bold_pos);
    assert_eq!(
        StyleWidget::FontFamilyBtn.tooltip_label(),
        Some("字体（点击选择或输入搜索）")
    );

    // 修改字体同步更新正在编辑的文本框与提交后的图元。
    session
        .canvas
        .begin_text_box(PhysicalPoint::new(140, 140), 260, true);
    for ch in "FontTest".chars() {
        session.canvas.push_text_char(ch);
    }
    session.canvas.set_text_font("Consolas".into());
    assert_eq!(
        session.canvas.editing_text.as_ref().unwrap().font_family,
        "Consolas"
    );
    session.canvas.commit_text();
    match &session.canvas.items[0] {
        crate::canvas::Annotation::Text { font_family, .. } => {
            assert_eq!(font_family, "Consolas");
        }
        _ => panic!("expected text annotation"),
    }

    // 再次选中已有文本框时恢复其字体到样式条状态。
    session.canvas.set_text_font("Arial".into());
    assert!(session
        .canvas
        .select_text_at(PhysicalPoint::new(160, 160))
        .is_some());
    assert_eq!(session.canvas.text_font, "Consolas");

    // 验证配置 TOML 持久化往返（含向后兼容缺省空串）。
    let mut cfg = crate::config::AppConfig::default();
    cfg.annotation.text_font = "Microsoft YaHei".into();
    let toml = cfg.to_toml_string();
    let parsed = crate::config::AppConfig::from_toml_str(&toml);
    assert_eq!(parsed.annotation.text_font, "Microsoft YaHei");
    let legacy = crate::config::AppConfig::from_toml_str("anno_text_bold = false\n");
    assert_eq!(legacy.annotation.text_font, "");
}

#[test]
fn double_click_copies_outside_annotations_and_preserves_annotation_hits() {
    let sel = PhysicalRect::new(100, 100, 500, 400);
    let mut session = dummy_demo_session();
    session.demo_canvas_mode = false;
    session.selection = Some(sel);
    session.canvas.active_tool = None;

    // 1. 矩形标注模式：画一个矩形后，双击矩形边框应保留编辑而不复制；双击选区内空白处应复制截图。
    session.canvas.active_tool = Some(ToolKind::Shape);
    session.canvas.shape_kind = crate::canvas::ShapeKind::Rect;
    session.on_left_down(PhysicalPoint::new(150, 150));
    session.on_left_up(PhysicalPoint::new(280, 260));
    assert_eq!(session.canvas.items.len(), 1);
    assert_eq!(session.on_double_click(PhysicalPoint::new(150, 200)), None);
    assert_eq!(
        session.on_double_click(PhysicalPoint::new(450, 350)),
        Some(CaptureOutcome::CopyImage(sel))
    );

    // 2. 箭头标注模式：双击箭头本体不复制，双击空白处复制。
    session.canvas.active_tool = Some(ToolKind::Arrow);
    session.on_left_down(PhysicalPoint::new(140, 320));
    session.on_left_up(PhysicalPoint::new(300, 320));
    assert_eq!(session.on_double_click(PhysicalPoint::new(220, 320)), None);
    assert_eq!(
        session.on_double_click(PhysicalPoint::new(480, 160)),
        Some(CaptureOutcome::CopyImage(sel))
    );

    // 3. 文字标注模式：双击第一击在空白处创建的空文本框应被清理并触发复制；双击已有文本不复制。
    session.canvas.active_tool = Some(ToolKind::Text);
    session.on_left_down(PhysicalPoint::new(160, 180));
    session.on_left_up(PhysicalPoint::new(160, 180));
    assert!(session.canvas.push_text_char('A'));
    session.canvas.commit_text();
    assert_eq!(session.on_double_click(PhysicalPoint::new(166, 180)), None);
    session.on_left_down(PhysicalPoint::new(440, 340));
    session.on_left_up(PhysicalPoint::new(440, 340));
    assert_eq!(
        session.on_double_click(PhysicalPoint::new(440, 340)),
        Some(CaptureOutcome::CopyImage(sel))
    );
    assert!(session.canvas.editing_text.is_none());

    // 4. 序号模式保留连点打标行为，不误触发复制；演示画布与选区外同样不触发复制。
    session.canvas.active_tool = Some(ToolKind::Step);
    assert_eq!(session.on_double_click(PhysicalPoint::new(450, 350)), None);
    session.canvas.active_tool = Some(ToolKind::Pen);
    assert_eq!(session.on_double_click(PhysicalPoint::new(50, 50)), None);
    session.demo_canvas_mode = true;
    assert_eq!(session.on_double_click(PhysicalPoint::new(450, 350)), None);
}

#[test]
fn selection_corner_handle_only_visible_when_hovering_top_right_zone() {
    let mut session = dummy_demo_session();
    session.demo_canvas_mode = false;
    session.selection = Some(PhysicalRect::new(100, 100, 500, 400));
    session.canvas.active_tool = None;

    // 光标在选区中央或左下角时不显示右上角圆角标识。
    session.on_mouse_move(PhysicalPoint::new(300, 300));
    assert!(!session.hovered_selection_corner);
    session.on_mouse_move(PhysicalPoint::new(120, 480));
    assert!(!session.hovered_selection_corner);

    // 移到右上角区域内（尚未精确压在圆角白点上）时显示标识，但不误触发拖拽命中。
    session.on_mouse_move(PhysicalPoint::new(560, 140));
    assert!(session.hovered_selection_corner);
    assert!(!session.hit_selection_corner_handle(PhysicalPoint::new(560, 140)));

    // 移到圆角控点本身时同时显示并命中拖拽。
    let cp = session
        .selection_corner_handle()
        .expect("corner handle available");
    session.on_mouse_move(cp);
    assert!(session.hovered_selection_corner);
    assert!(session.hit_selection_corner_handle(cp));

    // 圆角较大导致控点左移出右上角固定区域时，移到控点附近仍能唤出标识。
    session.capture_corner_radius = 60;
    let moved_cp = session.selection_corner_handle().unwrap();
    assert!(moved_cp.x < 600 - 56);
    session.on_mouse_move(PhysicalPoint::new(moved_cp.x + 8, moved_cp.y));
    assert!(session.hovered_selection_corner);
}

#[test]
fn hovering_drawn_lines_exposes_outline_and_click_selects() {
    let mut session = dummy_demo_session();
    session.selection = Some(PhysicalRect::new(0, 0, 1200, 800));

    // 1. 折线/直线：先画 A，再画 B（此时选中 B），悬浮 A 应暴露非活动态轮廓，点击即可选中 A。
    session.canvas.select_tool(ToolKind::Polyline);
    session.on_left_down(PhysicalPoint::new(100, 150));
    session.on_mouse_move(PhysicalPoint::new(350, 150));
    session.on_left_up(PhysicalPoint::new(350, 150));
    assert!(!session.canvas.is_drawing_polyline());

    session.on_left_down(PhysicalPoint::new(100, 300));
    session.on_mouse_move(PhysicalPoint::new(350, 300));
    session.on_left_up(PhysicalPoint::new(350, 300));
    assert_eq!(session.canvas.active_polyline_index(), Some(1));

    session.on_mouse_move(PhysicalPoint::new(220, 150));
    match session.hovered_line_outline() {
        Some(HoveredLine::Polyline { is_active, .. }) => assert!(!is_active),
        other => panic!("expected inactive polyline hover outline, got {other:?}"),
    }

    // 点击 A 选中后，悬浮 A 线身（避开中点弯曲控点）变为活动态轮廓；悬浮顶点或中点控点时不重复铺整线轮廓。
    session.on_left_down(PhysicalPoint::new(160, 150));
    session.on_left_up(PhysicalPoint::new(160, 150));
    assert_eq!(session.canvas.active_polyline_index(), Some(0));
    session.on_mouse_move(PhysicalPoint::new(160, 150));
    match session.hovered_line_outline() {
        Some(HoveredLine::Polyline { is_active, .. }) => assert!(is_active),
        other => panic!("expected active polyline hover outline, got {other:?}"),
    }
    session.on_mouse_move(PhysicalPoint::new(225, 150));
    assert!(session.hovered_line_outline().is_none());
    session.on_mouse_move(PhysicalPoint::new(100, 150));
    assert!(session.hovered_line_outline().is_none());

    // 2. 箭头：先画 C，再画 D（此时选中 D），悬浮 C 应暴露非活动态轮廓，点击即可选中 C。
    session.canvas.select_tool(ToolKind::Arrow);
    session.on_left_down(PhysicalPoint::new(500, 150));
    session.on_mouse_move(PhysicalPoint::new(720, 150));
    session.on_left_up(PhysicalPoint::new(720, 150));

    session.on_left_down(PhysicalPoint::new(500, 280));
    session.on_mouse_move(PhysicalPoint::new(720, 280));
    session.on_left_up(PhysicalPoint::new(720, 280));
    assert_eq!(session.canvas.active_arrow_index(), Some(3));

    session.on_mouse_move(PhysicalPoint::new(610, 150));
    match session.hovered_line_outline() {
        Some(HoveredLine::Arrow { is_active, .. }) => assert!(!is_active),
        other => panic!("expected inactive arrow hover outline, got {other:?}"),
    }
    session.on_left_down(PhysicalPoint::new(610, 150));
    session.on_left_up(PhysicalPoint::new(610, 150));
    assert_eq!(session.canvas.active_arrow_index(), Some(2));
    // 悬浮已选中箭头起点控点时不重复画整线轮廓。
    session.on_mouse_move(PhysicalPoint::new(500, 150));
    assert!(session.hovered_line_outline().is_none());
}

#[test]
fn hovering_drawn_shapes_exposes_outline_and_click_selects() {
    use crate::canvas::ShapeKind;
    let mut session = dummy_demo_session();
    session.selection = Some(PhysicalRect::new(0, 0, 1200, 800));

    // 画一个矩形和一个椭圆（画完后椭圆为当前选中）。
    session.canvas.select_tool(ToolKind::Shape);
    session.canvas.shape_kind = ShapeKind::Rect;
    session.on_left_down(PhysicalPoint::new(100, 100));
    session.on_mouse_move(PhysicalPoint::new(300, 260));
    session.on_left_up(PhysicalPoint::new(300, 260));

    session.canvas.shape_kind = ShapeKind::Ellipse;
    session.on_left_down(PhysicalPoint::new(400, 120));
    session.on_mouse_move(PhysicalPoint::new(620, 280));
    session.on_left_up(PhysicalPoint::new(620, 280));
    assert_eq!(session.canvas.active_shape_index(), Some(1));

    // 悬浮未选中矩形的边框：返回非活动态矩形轮廓。
    session.on_mouse_move(PhysicalPoint::new(100, 140));
    match session.hovered_line_outline() {
        Some(HoveredLine::Shape {
            kind, is_active, ..
        }) => {
            assert_eq!(kind, ShapeKind::Rect);
            assert!(!is_active);
        }
        other => panic!("expected inactive rect hover outline, got {other:?}"),
    }

    // 点击边框选中矩形后，悬浮其边框（避开中点与角点缩放控点）变为活动态轮廓；
    // 悬浮其缩放控点时不重复画整框轮廓。
    session.on_left_down(PhysicalPoint::new(100, 140));
    session.on_left_up(PhysicalPoint::new(100, 140));
    assert_eq!(session.canvas.active_shape_index(), Some(0));
    session.on_mouse_move(PhysicalPoint::new(100, 140));
    match session.hovered_line_outline() {
        Some(HoveredLine::Shape {
            kind, is_active, ..
        }) => {
            assert_eq!(kind, ShapeKind::Rect);
            assert!(is_active);
        }
        other => panic!("expected active rect hover outline, got {other:?}"),
    }
    session.on_mouse_move(PhysicalPoint::new(100, 180));
    assert!(session.hovered_line_outline().is_none());
    session.on_mouse_move(PhysicalPoint::new(100, 100));
    assert!(session.hovered_line_outline().is_none());

    // 悬浮未选中椭圆的右极点：返回非活动态椭圆轮廓，点击即可选中。
    session.on_mouse_move(PhysicalPoint::new(620, 200));
    match session.hovered_line_outline() {
        Some(HoveredLine::Shape {
            kind, is_active, ..
        }) => {
            assert_eq!(kind, ShapeKind::Ellipse);
            assert!(!is_active);
        }
        other => panic!("expected inactive ellipse hover outline, got {other:?}"),
    }
    session.on_left_down(PhysicalPoint::new(620, 200));
    session.on_left_up(PhysicalPoint::new(620, 200));
    assert_eq!(session.canvas.active_shape_index(), Some(1));
}

#[test]
fn capture_cursor_toggle_and_config_roundtrip() {
    let mut cfg = crate::config::AppConfig::default();
    assert!(!cfg.capture_cursor);
    assert!(cfg.sys_shortcuts.toggle_cursor.is_empty());
    cfg.capture_cursor = true;
    cfg.sys_shortcuts.toggle_cursor = "U".into();
    let toml = cfg.to_toml_string();
    assert!(toml.contains("capture_cursor = true"));
    assert!(toml.contains("toggle_cursor = \"U\""));
    let parsed = crate::config::AppConfig::from_toml_str(&toml);
    assert!(parsed.capture_cursor);
    assert_eq!(parsed.sys_shortcuts.toggle_cursor, "U");

    let mut session = dummy_demo_session();
    session.demo_canvas_mode = false;
    session.selection = Some(PhysicalRect::new(100, 100, 200, 200));
    // 本次未捕获光标时，切换会记住下次 F1 生效状态（applied_now = false）。
    assert_eq!(session.toggle_cursor(), Some((true, false)));
    assert_eq!(session.cursor_pref_next, Some(true));
    assert_eq!(session.toggle_cursor(), Some((false, false)));
    assert_eq!(session.cursor_pref_next, Some(false));
    assert!(session.visible_cursor().is_none());

    // 本次已捕获光标时，切换即时生效并同步记录下次 F1 默认状态（applied_now = true）。
    let cursor = rustpin_core::CapturedCursor::new(
        PhysicalRect::new(150, 150, 2, 2),
        [0, 0, 255, 255].repeat(4),
        [0, 0, 255, 255].repeat(4),
    )
    .unwrap();
    session.captured_cursor = Some(cursor);
    assert!(session.visible_cursor().is_none());
    assert_eq!(session.toggle_cursor(), Some((true, true)));
    assert!(session.show_cursor);
    assert_eq!(session.cursor_pref_next, Some(true));
    assert!(session.visible_cursor().is_some());

    // 选区移开光标范围后预览自动隐藏，且原始 snapshot 底图始终未被污染。
    session.selection = Some(PhysicalRect::new(400, 400, 100, 100));
    assert!(session.visible_cursor().is_none());
    assert_eq!(
        session
            .snapshot
            .pixel_at_global(PhysicalPoint::new(150, 150)),
        Some(Rgba::from_bgra([0x33, 0x33, 0x33, 0x33]))
    );
}

#[test]
fn save_group_dropdown_switches_mode_and_triggers_immediately() {
    let mut session = dummy_demo_session();
    session.demo_canvas_mode = false;
    let sel = PhysicalRect::new(100, 100, 320, 240);
    session.selection = Some(sel);

    let layout = session.toolbar_layout().expect("toolbar should exist");
    let chev = layout
        .save_chevron_rect
        .expect("save chevron should exist next to save button");
    assert!(layout
        .buttons
        .iter()
        .any(|b| b.action == ToolbarAction::Save));
    assert_eq!(
        session.hit_toolbar(PhysicalPoint::new(chev.x + 2, chev.y + 2)),
        Some(ToolbarAction::ToggleSaveMenu)
    );

    assert!(session
        .trigger_toolbar(ToolbarAction::ToggleSaveMenu)
        .is_none());
    assert_eq!(session.toolbar_menu, ToolbarMenu::SaveGroup);

    let menu = session.save_menu_layout().expect("save menu should open");
    assert!(session.point_in_toolbar_menu(PhysicalPoint::new(menu.rect.x + 4, menu.rect.y + 4)));
    let quick_rect = menu.items[1].3;
    let hit = session.hit_toolbar(PhysicalPoint::new(quick_rect.x + 6, quick_rect.y + 6));
    assert_eq!(
        hit,
        Some(ToolbarAction::SelectSaveGroupMode(SaveMode::QuickSave))
    );

    // 选中「快速保存」应立即记忆模式、收起菜单并返回 QuickSaveImage 动作。
    assert_eq!(
        session.trigger_toolbar(hit.unwrap()),
        Some(CaptureOutcome::QuickSaveImage(sel))
    );
    assert_eq!(session.save_mode, SaveMode::QuickSave);
    assert_eq!(session.toolbar_menu, ToolbarMenu::None);

    // 下次打开工具栏时主按钮直接呈现为 QuickSave。
    let layout2 = session.toolbar_layout().expect("toolbar should exist");
    assert!(layout2
        .buttons
        .iter()
        .any(|b| b.action == ToolbarAction::QuickSave));
    assert_eq!(
        session.trigger_toolbar(ToolbarAction::QuickSave),
        Some(CaptureOutcome::QuickSaveImage(sel))
    );
    // Ctrl+S 对应的 confirm_save 始终保留「另存为」语义。
    assert_eq!(session.confirm_save(), Some(CaptureOutcome::SaveImage(sel)));
}

#[test]
fn shape_spotlight_and_pen_highlighter_groups_roundtrip_and_switch() {
    let mut cfg = crate::config::AppConfig::default();
    cfg.annotation.shape_group_spotlight = true;
    cfg.annotation.pen_group_highlighter = true;
    cfg.annotation.spotlight_opacity = 65;
    cfg.annotation.spotlight_outlined = true;
    cfg.annotation.highlighter_mode = crate::canvas::StrokeMode::Rect;
    cfg.annotation.highlighter_blend = crate::canvas::BlendMode::Normal;
    cfg.annotation.highlighter_thickness = 22;
    cfg.annotation.highlighter_color = Rgba::new(0x52, 0xF0, 0x72, 0xFF);

    let toml = cfg.to_toml_string();
    let parsed = crate::config::AppConfig::from_toml_str(&toml);
    assert!(parsed.annotation.shape_group_spotlight);
    assert!(parsed.annotation.pen_group_highlighter);
    assert_eq!(parsed.annotation.spotlight_opacity, 65);
    assert!(parsed.annotation.spotlight_outlined);
    assert_eq!(
        parsed.annotation.highlighter_mode,
        crate::canvas::StrokeMode::Rect
    );
    assert_eq!(
        parsed.annotation.highlighter_blend,
        crate::canvas::BlendMode::Normal
    );
    assert_eq!(parsed.annotation.highlighter_thickness, 22);
    assert_eq!(
        parsed.annotation.highlighter_color,
        Rgba::new(0x52, 0xF0, 0x72, 0xFF)
    );

    let mut session = dummy_demo_session();
    session.demo_canvas_mode = false;
    session.selection = Some(PhysicalRect::new(100, 100, 480, 320));
    session.apply_annotation_prefs(&parsed.annotation);
    assert_eq!(session.shape_group_tool, ToolKind::Spotlight);
    assert_eq!(session.pen_group_tool, ToolKind::Highlighter);

    let tb = session.toolbar_layout().expect("toolbar should exist");
    let shape_chev = tb.shape_chevron_rect.expect("shape chevron should exist");
    let pen_chev = tb.pen_chevron_rect.expect("pen chevron should exist");
    assert_eq!(
        session.hit_toolbar(PhysicalPoint::new(shape_chev.x + 2, shape_chev.y + 2)),
        Some(ToolbarAction::ToggleShapeMenu)
    );
    assert_eq!(
        session.hit_toolbar(PhysicalPoint::new(pen_chev.x + 2, pen_chev.y + 2)),
        Some(ToolbarAction::TogglePenMenu)
    );

    session.select_shape_group_tool(ToolKind::Spotlight);
    assert_eq!(session.canvas.active_tool, Some(ToolKind::Spotlight));
    assert!(session.style_bar_layout().is_some());

    session.select_pen_group_tool(ToolKind::Highlighter);
    assert_eq!(session.canvas.active_tool, Some(ToolKind::Highlighter));
    assert!(session.style_bar_layout().is_some());
}
