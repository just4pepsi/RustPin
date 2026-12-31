//! 图像编辑器布局与控件命中几何计算。

use rustpin_core::{PhysicalPoint, PhysicalRect, Rgba};

use crate::canvas::ToolKind;
use crate::session::{
    font_list_popup_layout, font_list_scrollbar_rects, FontListLayout, FontPickerState,
};
use crate::text::{measure_text_width, TextStyle};
use crate::theme::ToolbarTheme;

use super::super::state::{EditorTool, ImageEditorDoc};

pub(super) const CANVAS_BG: Rgba = crate::theme::PANEL_CANVAS_BG;
pub(super) const CANVAS_DOT: Rgba = crate::theme::CONTROL_BORDER;
pub(super) const STRIP_FILL: Rgba = Rgba::new(0xFF, 0x4D, 0x4F, 0x3A);
pub(super) const STRIP_BORDER: Rgba = Rgba::new(0xF5, 0x4A, 0x4E, 0xDC);
pub(super) const CROP_MASK: Rgba = Rgba::new(0x10, 0x14, 0x1E, 0x62);

/// 编辑器内全部可交互控件标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorControl {
    ToggleTopmost,
    Minimize,
    Close,
    ZoomReset,
    Tool(EditorTool),
    Undo,
    Redo,
    ImportImage,
    Pin,
    Save,
    Copy,
    ConfirmCut,
    StyleColor(usize),
    StyleShapeRect,
    StyleShapeEllipse,
    StyleShapeFilled,
    StyleMosaicRect,
    StyleMosaicBrush,
    StyleMosaicPixelate,
    StyleMosaicBlur,
    StyleTextFont,
    StyleTextBold,
    StyleTextItalic,
    StyleTextOutline,
    StyleSizeMinus,
    StyleSizePlus,
    StyleStripAuto,
    StyleStripRow,
    StyleStripColumn,
    FontListItem(usize),
    FontListScroll,
    FontListBody,
}

impl EditorControl {
    pub fn tooltip_parts(self, topmost: bool) -> Option<(&'static str, &'static [&'static str])> {
        match self {
            Self::ToggleTopmost => Some((
                if topmost {
                    "取消置顶"
                } else {
                    "窗口置顶"
                },
                &[],
            )),
            Self::Minimize => Some(("最小化", &[])),
            Self::Close => Some(("关闭", &["Esc"])),
            Self::ZoomReset => Some(("切换适应窗口 / 100%", &["Ctrl+0"])),
            Self::Tool(EditorTool::StripCut) => Some(("条带裁切（再次点击切回拖动）", &[])),
            Self::Tool(EditorTool::RectCrop) => Some(("框选裁剪（再次点击切回拖动）", &[])),
            Self::Tool(EditorTool::Annotate(ToolKind::Shape)) => Some(("图形标注", &[])),
            Self::Tool(EditorTool::Annotate(ToolKind::Arrow)) => Some(("箭头", &[])),
            Self::Tool(EditorTool::Annotate(ToolKind::Pen)) => Some(("画笔", &[])),
            Self::Tool(EditorTool::Annotate(ToolKind::Mosaic)) => Some(("马赛克 / 模糊", &[])),
            Self::Tool(EditorTool::Annotate(ToolKind::Text)) => Some(("文字", &[])),
            Self::Tool(EditorTool::Annotate(ToolKind::Step)) => Some(("序号", &[])),
            Self::Tool(EditorTool::Annotate(ToolKind::Eraser)) => Some(("橡皮擦", &[])),
            Self::Undo => Some(("撤销", &["Ctrl+Z"])),
            Self::Redo => Some(("重做", &["Ctrl+Y"])),
            Self::ImportImage => Some(("导入图片（也支持直接拖入窗口）", &["Ctrl+O"])),
            Self::Pin => Some(("贴图到桌面", &[])),
            Self::Save => Some(("保存图片", &["Ctrl+S"])),
            Self::Copy => Some(("复制图片", &["Ctrl+C"])),
            Self::StyleShapeRect => Some(("矩形", &[])),
            Self::StyleShapeEllipse => Some(("椭圆", &[])),
            Self::StyleShapeFilled => Some(("切换填充 / 描边", &[])),
            Self::StyleMosaicRect => Some(("框选拖拽打码", &[])),
            Self::StyleMosaicBrush => Some(("画笔涂抹打码", &[])),
            Self::StyleMosaicPixelate => Some(("像素马赛克", &[])),
            Self::StyleMosaicBlur => Some(("高斯模糊", &[])),
            Self::StyleTextFont => Some(("字体（点击选择或输入搜索）", &[])),
            Self::StyleTextBold => Some(("加粗", &[])),
            Self::StyleTextItalic => Some(("斜体", &[])),
            Self::StyleTextOutline => Some(("文字描边", &[])),
            Self::StyleSizeMinus => Some(("减小粗细 / 字号", &[])),
            Self::StyleSizePlus => Some(("增大粗细 / 字号", &[])),
            Self::StyleStripAuto => Some(("自动按拖拽方向裁切行或列", &[])),
            Self::StyleStripRow => Some(("锁定裁剪行（删减横向整行）", &[])),
            Self::StyleStripColumn => Some(("锁定裁剪列（删减纵向整列）", &[])),
            Self::ConfirmCut
            | Self::StyleColor(_)
            | Self::Tool(EditorTool::Annotate(_))
            | Self::FontListItem(_)
            | Self::FontListScroll
            | Self::FontListBody => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ControlHit {
    pub id: EditorControl,
    pub rect: PhysicalRect,
}

/// 编辑器完整几何布局（每帧根据客户区宽高与当前工具状态纯函数计算）。
pub struct EditorLayout {
    pub scale: f32,
    pub width: i32,
    pub height: i32,
    pub title_h: i32,
    pub footer_h: i32,
    pub canvas_rect: PhysicalRect,
    pub style_bar_rect: Option<PhysicalRect>,
    pub font_popup: Option<FontListLayout>,
    pub dividers: Vec<i32>,
    pub hits: Vec<ControlHit>,
}

impl EditorLayout {
    pub fn compute(width: i32, height: i32, scale: f32, doc: &ImageEditorDoc) -> Self {
        Self::compute_with_font_picker(width, height, scale, doc, None)
    }

    pub fn compute_with_font_picker(
        width: i32,
        height: i32,
        scale: f32,
        doc: &ImageEditorDoc,
        font_picker: Option<&FontPickerState>,
    ) -> Self {
        let s = scale.clamp(1.0, 3.0);
        let title_h = (42.0 * s).round() as i32;
        let footer_h = (48.0 * s).round() as i32;
        let pad_x = (14.0 * s).round() as i32;
        let canvas_w = (width - pad_x * 2).max(120);
        let canvas_h = (height - title_h - footer_h).max(120);
        let canvas_rect = PhysicalRect::new(pad_x, title_h, canvas_w as u32, canvas_h as u32);

        let mut hits = Vec::with_capacity(32);
        let mut dividers = Vec::with_capacity(4);

        // 1. 顶部右侧窗口按钮：置顶、最小化、关闭
        let cap_w = (32.0 * s).round() as i32;
        let cap_h = (28.0 * s).round() as i32;
        let cap_gap = (4.0 * s).round() as i32;
        let cap_y = (title_h - cap_h) / 2;
        let close_x = width - pad_x - cap_w;
        let min_x = close_x - cap_gap - cap_w;
        let pin_x = min_x - cap_gap - cap_w;
        hits.push(ControlHit {
            id: EditorControl::ToggleTopmost,
            rect: PhysicalRect::new(pin_x, cap_y, cap_w as u32, cap_h as u32),
        });
        hits.push(ControlHit {
            id: EditorControl::Minimize,
            rect: PhysicalRect::new(min_x, cap_y, cap_w as u32, cap_h as u32),
        });
        hits.push(ControlHit {
            id: EditorControl::Close,
            rect: PhysicalRect::new(close_x, cap_y, cap_w as u32, cap_h as u32),
        });

        // 2. 底部状态栏左侧：缩放比例点击区 + 拖动/编辑模式徽标
        let footer_y = height - footer_h;
        let zoom_text = format!("缩放: {}%", doc.viewport.zoom_percent());
        let zoom_w = measure_text_width(&zoom_text, TextStyle::UiRegular, s).ceil() as i32
            + (12.0 * s).round() as i32;
        let stat_h = (26.0 * s).round() as i32;
        let stat_y = footer_y + (footer_h - stat_h) / 2;
        hits.push(ControlHit {
            id: EditorControl::ZoomReset,
            rect: PhysicalRect::new(
                pad_x - (4.0 * s).round() as i32,
                stat_y,
                zoom_w as u32,
                stat_h as u32,
            ),
        });

        // 3. 底部栏右侧：紧凑单排工具与导出操作栏（与全局 ToolbarTheme 保持一致）
        let t = ToolbarTheme::for_scale(s);
        let btn_sz = t.btn_size;
        let btn_gap = t.gap;
        let div_w = t.divider_w;
        let btn_y = footer_y + (footer_h - btn_sz) / 2;

        let groups: [&[EditorControl]; 4] = [
            &[
                EditorControl::Tool(EditorTool::StripCut),
                EditorControl::Tool(EditorTool::RectCrop),
            ],
            &[
                EditorControl::Tool(EditorTool::Annotate(ToolKind::Shape)),
                EditorControl::Tool(EditorTool::Annotate(ToolKind::Arrow)),
                EditorControl::Tool(EditorTool::Annotate(ToolKind::Pen)),
                EditorControl::Tool(EditorTool::Annotate(ToolKind::Mosaic)),
                EditorControl::Tool(EditorTool::Annotate(ToolKind::Text)),
                EditorControl::Tool(EditorTool::Annotate(ToolKind::Step)),
                EditorControl::Tool(EditorTool::Annotate(ToolKind::Eraser)),
            ],
            &[EditorControl::Undo, EditorControl::Redo],
            &[
                EditorControl::ImportImage,
                EditorControl::Pin,
                EditorControl::Save,
                EditorControl::Copy,
            ],
        ];

        let total_btns: usize = groups.iter().map(|g| g.len()).sum();
        let total_gaps = total_btns.saturating_sub(groups.len());
        let bar_w = total_btns as i32 * btn_sz
            + total_gaps as i32 * btn_gap
            + (groups.len() as i32 - 1) * div_w;
        let mut bx = (width - pad_x - bar_w).max(pad_x + (180.0 * s).round() as i32);

        for (gi, group) in groups.iter().enumerate() {
            if gi > 0 {
                dividers.push(bx + div_w / 2);
                bx += div_w;
            }
            for (bi, &ctrl) in group.iter().enumerate() {
                if bi > 0 {
                    bx += btn_gap;
                }
                hits.push(ControlHit {
                    id: ctrl,
                    rect: PhysicalRect::new(bx, btn_y, btn_sz as u32, btn_sz as u32),
                });
                bx += btn_sz;
            }
        }

        // 4. 仅当工具栏选中了需要二级选项的工具时，在画布底部居中排布悬浮胶囊条
        let style_bar_rect = match doc.active_tool {
            Some(EditorTool::StripCut) => Some(layout_strip_axis_bar(canvas_rect, s, &mut hits)),
            Some(EditorTool::Annotate(kind)) => {
                Some(layout_annotation_style_bar(canvas_rect, s, kind, &mut hits))
            }
            Some(EditorTool::RectCrop) | None => None,
        };

        // 5. 若存在待确认的条带裁切 / 框选裁剪，追加居中悬浮「裁剪」按钮（最高命中优先级）
        if let Some(cut_rc) = doc.cut_confirm_button_rect(canvas_rect, s) {
            hits.push(ControlHit {
                id: EditorControl::ConfirmCut,
                rect: cut_rc,
            });
        }

        // 6. 字体下拉列表弹层（文字工具激活且下拉框打开时叠加在最顶层）
        let mut font_popup = None;
        if doc.active_tool == Some(EditorTool::Annotate(ToolKind::Text)) {
            if let Some(picker) = font_picker {
                if let Some(btn_rc) = hits
                    .iter()
                    .find(|h| h.id == EditorControl::StyleTextFont)
                    .map(|h| h.rect)
                {
                    let bounds = PhysicalRect::new(0, 0, width.max(1) as u32, height.max(1) as u32);
                    let pop = font_list_popup_layout(btn_rc, bounds, s, picker);
                    hits.push(ControlHit {
                        id: EditorControl::FontListBody,
                        rect: pop.rect,
                    });
                    if let Some((hit_track, _)) = font_list_scrollbar_rects(
                        pop.rect,
                        pop.scale,
                        pop.scroll_offset,
                        pop.total_count,
                        pop.max_visible,
                    ) {
                        hits.push(ControlHit {
                            id: EditorControl::FontListScroll,
                            rect: hit_track,
                        });
                    }
                    for &(abs_idx, _, _, item_rc) in &pop.items {
                        hits.push(ControlHit {
                            id: EditorControl::FontListItem(abs_idx),
                            rect: item_rc,
                        });
                    }
                    font_popup = Some(pop);
                }
            }
        }

        Self {
            scale: s,
            width,
            height,
            title_h,
            footer_h,
            canvas_rect,
            style_bar_rect,
            font_popup,
            dividers,
            hits,
        }
    }

    /// 倒序命中测试，确保悬浮按钮（「裁剪」胶囊与样式条）优先于底层控件响应。
    pub fn hit_test(&self, pt: PhysicalPoint) -> Option<ControlHit> {
        self.hits
            .iter()
            .rev()
            .copied()
            .find(|h| h.rect.contains(pt))
    }

    pub fn is_titlebar_drag_area(&self, pt: PhysicalPoint) -> bool {
        pt.y >= 0 && pt.y < self.title_h && self.hit_test(pt).is_none()
    }

    /// 仅原地刷新悬浮「裁剪」确认按钮的命中矩形，避免拖拽画布时每帧全量重建布局与测字。
    pub fn sync_cut_confirm_button(&mut self, doc: &ImageEditorDoc) {
        let next = doc.cut_confirm_button_rect(self.canvas_rect, self.scale);
        let existing = self
            .hits
            .iter()
            .position(|h| h.id == EditorControl::ConfirmCut);
        match (existing, next) {
            (Some(idx), Some(rect)) => self.hits[idx].rect = rect,
            (Some(idx), None) => {
                self.hits.remove(idx);
            }
            (None, Some(rect)) => {
                self.hits.push(ControlHit {
                    id: EditorControl::ConfirmCut,
                    rect,
                });
            }
            (None, None) => {}
        }
    }

    /// 返回包含圆角画布框外缘 1px 抗锯齿描边在内的局部重绘矩形。
    pub fn canvas_paint_rect(&self) -> PhysicalRect {
        let x0 = (self.canvas_rect.x - 1).max(0);
        let y0 = (self.canvas_rect.y - 1).max(0);
        let x1 = (self.canvas_rect.right() + 1).min(self.width);
        let y1 = (self.canvas_rect.bottom() + 1).min(self.height);
        PhysicalRect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
    }
}

fn layout_strip_axis_bar(
    canvas_rect: PhysicalRect,
    s: f32,
    hits: &mut Vec<ControlHit>,
) -> PhysicalRect {
    let pill_h = (34.0 * s).round() as i32;
    let pad_x = (8.0 * s).round() as i32;
    let btn_h = (24.0 * s).round() as i32;
    let gap = (4.0 * s).round() as i32;
    let w_auto = (46.0 * s).round() as i32;
    let w_axis = (56.0 * s).round() as i32;
    let pill_w = pad_x * 2 + w_auto + w_axis * 2 + gap * 2;
    let px = canvas_rect.x + (canvas_rect.width as i32 - pill_w) / 2;
    let py = (canvas_rect.bottom() - pill_h - (12.0 * s).round() as i32).max(canvas_rect.y + 8);
    let by = py + (pill_h - btn_h) / 2;

    let mut cx = px + pad_x;
    for (id, bw) in [
        (EditorControl::StyleStripAuto, w_auto),
        (EditorControl::StyleStripRow, w_axis),
        (EditorControl::StyleStripColumn, w_axis),
    ] {
        hits.push(ControlHit {
            id,
            rect: PhysicalRect::new(cx, by, bw as u32, btn_h as u32),
        });
        cx += bw + gap;
    }
    PhysicalRect::new(px, py, pill_w as u32, pill_h as u32)
}

fn layout_annotation_style_bar(
    canvas_rect: PhysicalRect,
    s: f32,
    kind: ToolKind,
    hits: &mut Vec<ControlHit>,
) -> PhysicalRect {
    let pill_h = (36.0 * s).round() as i32;
    let pad_x = (10.0 * s).round() as i32;
    let btn = (26.0 * s).round() as i32;
    let gap = (4.0 * s).round() as i32;
    let dot = (18.0 * s).round() as i32;
    let dot_gap = (6.0 * s).round() as i32;
    let val_w = (30.0 * s).round() as i32;
    let div_w = (10.0 * s).round() as i32;

    let has_colors = !matches!(kind, ToolKind::Mosaic | ToolKind::Eraser);
    let mut inner_w = 0i32;

    if kind == ToolKind::Shape {
        inner_w += btn * 3 + gap * 2 + div_w;
    } else if kind == ToolKind::Mosaic {
        inner_w += btn * 2 + gap + div_w + (54.0 * s).round() as i32 * 2 + gap + div_w;
    } else if kind == ToolKind::Text {
        let font_w = (136.0 * s).round() as i32;
        inner_w += font_w + gap + btn * 3 + gap * 2 + div_w;
    }

    if has_colors {
        inner_w += 6 * dot + 5 * dot_gap + div_w;
    }
    // 粗细 / 字号 / 强度步进器 (- value +)
    inner_w += btn * 2 + val_w + gap * 2;

    let pill_w = inner_w + pad_x * 2;
    let px = canvas_rect.x + (canvas_rect.width as i32 - pill_w) / 2;
    let py = (canvas_rect.bottom() - pill_h - (12.0 * s).round() as i32).max(canvas_rect.y + 8);
    let pill_rect = PhysicalRect::new(px, py, pill_w as u32, pill_h as u32);

    let mut cx = px + pad_x;
    let by = py + (pill_h - btn) / 2;

    if kind == ToolKind::Shape {
        for ctrl in [
            EditorControl::StyleShapeRect,
            EditorControl::StyleShapeEllipse,
            EditorControl::StyleShapeFilled,
        ] {
            hits.push(ControlHit {
                id: ctrl,
                rect: PhysicalRect::new(cx, by, btn as u32, btn as u32),
            });
            cx += btn + gap;
        }
        cx = cx - gap + div_w;
    } else if kind == ToolKind::Mosaic {
        for ctrl in [
            EditorControl::StyleMosaicRect,
            EditorControl::StyleMosaicBrush,
        ] {
            hits.push(ControlHit {
                id: ctrl,
                rect: PhysicalRect::new(cx, by, btn as u32, btn as u32),
            });
            cx += btn + gap;
        }
        cx = cx - gap + div_w;
        let seg_w = (54.0 * s).round() as i32;
        for ctrl in [
            EditorControl::StyleMosaicPixelate,
            EditorControl::StyleMosaicBlur,
        ] {
            hits.push(ControlHit {
                id: ctrl,
                rect: PhysicalRect::new(cx, by, seg_w as u32, btn as u32),
            });
            cx += seg_w + gap;
        }
        cx = cx - gap + div_w;
    } else if kind == ToolKind::Text {
        let font_w = (136.0 * s).round() as i32;
        hits.push(ControlHit {
            id: EditorControl::StyleTextFont,
            rect: PhysicalRect::new(cx, by, font_w as u32, btn as u32),
        });
        cx += font_w + gap;
        for ctrl in [
            EditorControl::StyleTextBold,
            EditorControl::StyleTextItalic,
            EditorControl::StyleTextOutline,
        ] {
            hits.push(ControlHit {
                id: ctrl,
                rect: PhysicalRect::new(cx, by, btn as u32, btn as u32),
            });
            cx += btn + gap;
        }
        cx = cx - gap + div_w;
    }

    if has_colors {
        let dy = py + (pill_h - dot) / 2;
        for i in 0..6 {
            hits.push(ControlHit {
                id: EditorControl::StyleColor(i),
                rect: PhysicalRect::new(cx, dy, dot as u32, dot as u32),
            });
            cx += dot + dot_gap;
        }
        cx = cx - dot_gap + div_w;
    }

    hits.push(ControlHit {
        id: EditorControl::StyleSizeMinus,
        rect: PhysicalRect::new(cx, by, btn as u32, btn as u32),
    });
    cx += btn + gap + val_w + gap;
    hits.push(ControlHit {
        id: EditorControl::StyleSizePlus,
        rect: PhysicalRect::new(cx, by, btn as u32, btn as u32),
    });

    pill_rect
}

pub fn compute_empty_layout(width: i32, height: i32, scale: f32) -> EditorLayout {
    let s = scale.clamp(1.0, 3.0);
    let title_h = (42.0 * s).round() as i32;
    let footer_h = (42.0 * s).round() as i32;
    let pad_x = (14.0 * s).round() as i32;
    let canvas_w = (width - pad_x * 2).max(120);
    let canvas_h = (height - title_h - footer_h).max(120);
    let canvas_rect = PhysicalRect::new(pad_x, title_h, canvas_w as u32, canvas_h as u32);

    let mut hits = Vec::with_capacity(4);
    let cap_w = (32.0 * s).round() as i32;
    let cap_h = (28.0 * s).round() as i32;
    let cap_gap = (4.0 * s).round() as i32;
    let cap_y = (title_h - cap_h) / 2;
    let close_x = width - pad_x - cap_w;
    let min_x = close_x - cap_gap - cap_w;
    let pin_x = min_x - cap_gap - cap_w;
    hits.push(ControlHit {
        id: EditorControl::ToggleTopmost,
        rect: PhysicalRect::new(pin_x, cap_y, cap_w as u32, cap_h as u32),
    });
    hits.push(ControlHit {
        id: EditorControl::Minimize,
        rect: PhysicalRect::new(min_x, cap_y, cap_w as u32, cap_h as u32),
    });
    hits.push(ControlHit {
        id: EditorControl::Close,
        rect: PhysicalRect::new(close_x, cap_y, cap_w as u32, cap_h as u32),
    });

    // 中央圆角虚线卡片内的蓝色主按钮「导入图片」
    let btn_w = (148.0 * s).round() as i32;
    let btn_h = (40.0 * s).round() as i32;
    let bx = canvas_rect.x + (canvas_rect.width as i32 - btn_w) / 2;
    let by = canvas_rect.y + (canvas_rect.height as i32 / 2) + (42.0 * s).round() as i32;
    hits.push(ControlHit {
        id: EditorControl::ImportImage,
        rect: PhysicalRect::new(bx, by, btn_w as u32, btn_h as u32),
    });

    EditorLayout {
        scale: s,
        width,
        height,
        title_h,
        footer_h,
        canvas_rect,
        style_bar_rect: None,
        font_popup: None,
        dividers: Vec::new(),
        hits,
    }
}
