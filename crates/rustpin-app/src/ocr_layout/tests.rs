//! 流式逐字划选与无边框可滚动译文画布单元测试。

use rustpin_core::{CapturedFrame, PhysicalPoint, PhysicalRect};
use rustpin_ocr::{OcrLine, OcrResult, OcrWord};

use super::{OcrTextFlow, TransCanvasLayout};

fn sample_two_line_ocr() -> OcrResult {
    // 模拟微信 / Windows OCR 输出：首行含中英混排词块，次行无词块需按字宽切分。
    OcrResult {
        lines: vec![
            OcrLine {
                text: "优化: 关于页复制 macOS 单测".into(),
                bounds: PhysicalRect::new(20, 20, 260, 26),
                words: vec![
                    OcrWord {
                        text: "优化:".into(),
                        bounds: PhysicalRect::new(20, 20, 50, 26),
                    },
                    OcrWord {
                        text: "关于页复制".into(),
                        bounds: PhysicalRect::new(80, 20, 100, 26),
                    },
                    OcrWord {
                        text: "macOS".into(),
                        bounds: PhysicalRect::new(190, 20, 50, 26),
                    },
                    OcrWord {
                        text: "单测".into(),
                        bounds: PhysicalRect::new(248, 20, 32, 26),
                    },
                ],
            },
            OcrLine {
                text: "第二行完整内容".into(),
                bounds: PhysicalRect::new(20, 62, 168, 26),
                words: Vec::new(),
            },
        ],
    }
}

#[test]
fn partial_line_drag_selects_exact_characters_and_single_highlight_bar() {
    let mut flow =
        OcrTextFlow::from_ocr_result(&sample_two_line_ocr(), PhysicalPoint::new(100, 50));
    assert_eq!(flow.lines.len(), 2);

    // 从首行“关于页复制”开头向右拖到“macOS”末尾，应精准截取子串并输出单条连续高亮矩形。
    flow.begin_drag(PhysicalPoint::new(181, 63));
    flow.update_drag(PhysicalPoint::new(340, 63));
    flow.end_drag();

    assert!(flow.has_selection());
    assert_eq!(flow.selected_text(), "关于页复制 macOS");
    let rects = flow.selection_rects();
    assert_eq!(rects.len(), 1);
    assert!(rects[0].width > 120);
    assert!(flow.caret_rect().is_some());
}

#[test]
fn backward_multiline_drag_extracts_reading_order_span() {
    let mut flow = OcrTextFlow::from_ocr_result(&sample_two_line_ocr(), PhysicalPoint::default());

    // 从第二行中段反向拖回第一行中段（模拟倒拖划选）。
    flow.begin_drag(PhysicalPoint::new(92, 74));
    flow.update_drag(PhysicalPoint::new(190, 32));
    flow.end_drag();

    let picked = flow.selected_text();
    assert!(picked.contains("macOS 单测"), "picked={picked:?}");
    assert!(picked.contains('\n'), "跨行划选应包含换行: {picked:?}");
    assert!(picked.contains("第二行"), "picked={picked:?}");
    assert_eq!(flow.selection_rects().len(), 2);
}

#[test]
fn click_without_drag_clears_selection_and_double_click_selects_line() {
    let mut flow = OcrTextFlow::from_ocr_result(&sample_two_line_ocr(), PhysicalPoint::default());

    assert!(flow.double_click(PhysicalPoint::new(50, 74)));
    assert_eq!(flow.selected_text(), "第二行完整内容");

    // 仅单击不拖动应清除选区，恢复复制全文模式。
    flow.begin_drag(PhysicalPoint::new(10, 10));
    flow.end_drag();
    assert!(!flow.has_selection());
    assert!(flow.selected_text().contains("优化:"));
    assert!(flow.selected_text().contains("第二行完整内容"));
}

#[test]
fn select_all_covers_every_line() {
    let mut flow = OcrTextFlow::from_ocr_result(&sample_two_line_ocr(), PhysicalPoint::default());
    assert!(flow.select_all());
    assert_eq!(flow.selection_rects().len(), 2);
    assert_eq!(
        flow.selected_text(),
        "优化: 关于页复制 macOS 单测\n第二行完整内容"
    );
}

#[test]
fn long_translation_preserves_positions_stays_bounded_and_scrolls_internally() {
    let sel = PhysicalRect::new(100, 100, 320, 110);
    let line_bounds = vec![
        PhysicalRect::new(120, 116, 180, 24),
        PhysicalRect::new(160, 168, 140, 24),
    ];
    let long_en_1 = "Optimize copying concise diagnostic information on the About page and fix the macOS unit test failure";
    let long_en_2 = "Record the actual Slint rendering backend details including FemtoVG OpenGL or software fallback";
    let full = format!("{long_en_1}\n{long_en_2}");

    // 生成深色背景底图以验证局部采样并自动匹配亮色文字。
    let mut bgra = vec![0u8; 600 * 400 * 4];
    for px in bgra.as_chunks_mut::<4>().0 {
        px[0] = 0x1E;
        px[1] = 0x18;
        px[2] = 0x14;
        px[3] = 0xFF;
    }
    let snapshot = CapturedFrame {
        bounds: PhysicalRect::new(0, 0, 600, 400),
        bgra,
    };

    let layout = TransCanvasLayout::build(
        sel,
        &line_bounds,
        &[long_en_1.to_string(), long_en_2.to_string()],
        &full,
        Some(&snapshot),
        1.0,
    )
    .expect("build trans canvas");

    // 1. 保留原图位置与缩进（不挤在左上角一坨），且严格不越出选区右边界。
    assert_eq!(layout.rect, sel);
    assert_eq!(layout.blocks.len(), 2);
    assert_eq!(layout.blocks[0].rect.x, 120);
    assert_eq!(layout.blocks[0].rect.y, 116);
    assert_eq!(layout.blocks[1].rect.x, 160);
    assert!(layout.blocks[0].rect.right() <= sel.right());
    assert!(layout.blocks[1].rect.right() <= sel.right());
    // 2. 纵向自动防重叠并触发内部滚动。
    assert!(layout.blocks[1].rect.y >= layout.blocks[0].rect.bottom());
    assert!(layout.max_scroll_y > 0, "长译文应触发内部滚动");
    assert!(layout.scrollbar_thumb(0, 1.0).is_some());
    assert!(layout.blocks[0].bg_color.r < 50);
    assert_eq!(layout.blocks[0].bg_color.a, 0xFF);
    assert!(layout.blocks[0].fg_color.r > 220);

    // 3. 合成「贴图」时必须保持原始选区尺寸，不向外扩展画布。
    let cropped = snapshot.crop_global(sel).expect("crop sel");
    let composited = layout.composite_onto_frame(&cropped, 0, 1.0);
    assert_eq!(composited.bounds, cropped.bounds);

    // 4. 独立窗口预渲染帧保持宽度严格一致、高度容纳全部译文。
    let full_img = layout.render_full_image(&cropped);
    assert_eq!(full_img.width(), sel.width);
    assert!(full_img.height() > sel.height);
}

#[test]
fn translated_canvas_supports_character_level_selection_and_soft_wrap_join() {
    let sel = PhysicalRect::new(0, 0, 260, 120);
    let line_bounds = vec![
        PhysicalRect::new(10, 10, 180, 24),
        PhysicalRect::new(10, 44, 140, 24),
    ];
    let t1 = "Optimize copying concise diagnostic info on the About page";
    let t2 = "Second translated line";
    let full = format!("{t1}\n{t2}");
    let layout = TransCanvasLayout::build(
        sel,
        &line_bounds,
        &[t1.to_string(), t2.to_string()],
        &full,
        None,
        1.0,
    )
    .expect("build trans canvas");

    let mut flow = OcrTextFlow::from_trans_canvas(&layout);
    assert!(
        flow.lines.len() >= 3,
        "长英文首段应拆为多条视觉行，当前行数={}",
        flow.lines.len()
    );

    // 1. 仅划选首条视觉行的前半段，应只复制选中子串。
    let first = &flow.lines[0];
    let mid_x = first.bounds.x + first.bounds.width as i32 / 2;
    let mid_y = first.bounds.y + first.bounds.height as i32 / 2;
    flow.begin_drag(PhysicalPoint::new(first.bounds.x, mid_y));
    flow.update_drag(PhysicalPoint::new(mid_x, mid_y));
    flow.end_drag();
    let partial = flow.selected_text();
    assert!(!partial.is_empty());
    assert!(partial.len() < t1.len(), "partial={partial:?}");
    assert!(t1.starts_with(&partial), "partial={partial:?}, t1={t1:?}");

    // 2. 全选所有译文视觉行时，同段软换行不应凭空插入换行，跨段应保留换行。
    assert!(flow.select_all());
    assert_eq!(flow.selected_text(), full);
}

#[test]
fn per_char_digit_and_ascii_words_do_not_gain_extra_spaces() {
    // 模拟微信本地 OCR（MMMojo）按单字符返回 words，即使字框之间存在一定间隔，
    // 复制结果也必须严格与 line.text 一致，不得在连续数字或英文单词内插入空格。
    let ocr = OcrResult {
        lines: vec![OcrLine {
            text: "编号 20261230 Hello World".into(),
            bounds: PhysicalRect::new(0, 0, 320, 20),
            words: vec![
                OcrWord {
                    text: "编".into(),
                    bounds: PhysicalRect::new(0, 0, 18, 20),
                },
                OcrWord {
                    text: "号".into(),
                    bounds: PhysicalRect::new(18, 0, 18, 20),
                },
                OcrWord {
                    text: "2".into(),
                    bounds: PhysicalRect::new(44, 0, 10, 20),
                },
                OcrWord {
                    text: "0".into(),
                    bounds: PhysicalRect::new(56, 0, 10, 20),
                },
                OcrWord {
                    text: "2".into(),
                    bounds: PhysicalRect::new(68, 0, 10, 20),
                },
                OcrWord {
                    text: "6".into(),
                    bounds: PhysicalRect::new(80, 0, 10, 20),
                },
                OcrWord {
                    text: "1".into(),
                    bounds: PhysicalRect::new(98, 0, 6, 20),
                },
                OcrWord {
                    text: "2".into(),
                    bounds: PhysicalRect::new(110, 0, 10, 20),
                },
                OcrWord {
                    text: "3".into(),
                    bounds: PhysicalRect::new(122, 0, 10, 20),
                },
                OcrWord {
                    text: "0".into(),
                    bounds: PhysicalRect::new(134, 0, 10, 20),
                },
                OcrWord {
                    text: "H".into(),
                    bounds: PhysicalRect::new(154, 0, 12, 20),
                },
                OcrWord {
                    text: "e".into(),
                    bounds: PhysicalRect::new(166, 0, 10, 20),
                },
                OcrWord {
                    text: "l".into(),
                    bounds: PhysicalRect::new(176, 0, 5, 20),
                },
                OcrWord {
                    text: "l".into(),
                    bounds: PhysicalRect::new(181, 0, 5, 20),
                },
                OcrWord {
                    text: "o".into(),
                    bounds: PhysicalRect::new(186, 0, 10, 20),
                },
                OcrWord {
                    text: "W".into(),
                    bounds: PhysicalRect::new(206, 0, 14, 20),
                },
                OcrWord {
                    text: "o".into(),
                    bounds: PhysicalRect::new(220, 0, 10, 20),
                },
                OcrWord {
                    text: "r".into(),
                    bounds: PhysicalRect::new(230, 0, 8, 20),
                },
                OcrWord {
                    text: "l".into(),
                    bounds: PhysicalRect::new(238, 0, 5, 20),
                },
                OcrWord {
                    text: "d".into(),
                    bounds: PhysicalRect::new(243, 0, 10, 20),
                },
            ],
        }],
    };

    let mut flow = OcrTextFlow::from_ocr_result(&ocr, PhysicalPoint::default());
    assert!(flow.select_all());
    assert_eq!(flow.selected_text(), "编号 20261230 Hello World");

    // 仅划选连续数字区域，也应得到紧凑的 "20261230"。
    flow.begin_drag(PhysicalPoint::new(45, 10));
    flow.update_drag(PhysicalPoint::new(144, 10));
    flow.end_drag();
    assert_eq!(flow.selected_text(), "20261230");
}

#[test]
fn misaligned_words_fall_back_to_authoritative_line_text() {
    let ocr = OcrResult {
        lines: vec![OcrLine {
            text: "123456".into(),
            bounds: PhysicalRect::new(0, 0, 90, 20),
            words: vec![
                OcrWord {
                    text: "12".into(),
                    bounds: PhysicalRect::new(0, 0, 30, 20),
                },
                OcrWord {
                    text: "3".into(),
                    bounds: PhysicalRect::new(30, 0, 15, 20),
                },
            ],
        }],
    };

    let mut flow = OcrTextFlow::from_ocr_result(&ocr, PhysicalPoint::default());
    assert!(flow.select_all());
    assert_eq!(flow.selected_text(), "123456");
}
