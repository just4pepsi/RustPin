//! 录屏实时全功能标注透明分层浮窗（Windows 原生 `WS_EX_LAYERED` + `UpdateLayeredWindow`）。
//!
//! 设计要点：
//! - 复用项目完整的 [`CaptureSession`] + [`AnnotationCanvas`] + [`crate::render::render_record_annot_transparent`]，
//!   在录屏准备、录制与暂停期间提供 100% 完整的标注能力：形状（矩形/椭圆/填充/圆角/5 种线型/拖拽缩放）、
//!   平滑画笔、7 种样式可弯曲箭头、可弯曲折线、内联中英文/IME 文本、自动递增序列号、
//!   实时视频马赛克/高斯模糊、框选/画笔橡皮擦、完整 HSVA 调色板、撤销/重做与一键清空；
//! - **一体双排融合控制**：主标注按钮（指针穿透、工具切换、样式开关、撤销、清空）全部融合进
//!   `RecordBarWindow` 第二排，不再在选区上方额外悬浮独立主工具栏；二级样式条紧贴 `RecordBarWindow` 按需展开；
//! - **持续绘画 + 随时操控工具栏**：
//!   - 绘画态去掉 `WS_EX_TRANSPARENT`，在录制选区内铺设肉眼不可见的 `alpha=1` 承接层，支持进入录屏即直接持续绘制；
//!   - 选区外保持 `alpha=0` 且 `RecordBarWindow` 始终维持在更高 `HWND_TOPMOST` 层级，录制中可随时暂停/停止/切工具/开关音频而不打断绘画；
//!   - 切换指针穿透态后恢复 `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`，已绘制标注继续悬浮保留并烧录进视频，
//!     鼠标与键盘 100% 穿透直达底层应用；
//! - Windows 10 2004+ 启用 `WDA_EXCLUDEFROMCAPTURE`，使样式条、控点与文本光标绝不入镜，
//!   成片由后台编码线程通过 [`AnnotationBurnBus`] 将矢量标注与实时画面马赛克/模糊烧录进视频帧。

use std::sync::Arc;

use rustpin_core::PhysicalRect;

use crate::canvas::ToolKind;
use crate::config::AnnotationPrefs;
use crate::floating_ui::supports_exclude_from_capture;

use super::worker::AnnotationBurnBus;

pub(super) fn tool_kind_key(tool: Option<ToolKind>) -> &'static str {
    match tool {
        Some(ToolKind::Pen | ToolKind::Highlighter) => "pen",
        Some(ToolKind::Shape | ToolKind::Spotlight) => "shape",
        Some(ToolKind::Arrow) => "arrow",
        Some(ToolKind::Polyline) => "polyline",
        Some(ToolKind::Text | ToolKind::Watermark) => "text",
        Some(ToolKind::Step) => "step",
        Some(ToolKind::Mosaic) => "mosaic",
        Some(ToolKind::Eraser) => "eraser",
        None => "",
    }
}

/// 跨平台录屏实时标注浮窗控制器。
pub(super) struct RecordAnnotOverlay {
    #[cfg(target_os = "windows")]
    inner: win::WinAnnotController,
    #[cfg(not(target_os = "windows"))]
    _phantom: (),
    interactive: bool,
    active_tool: ToolKind,
    style_bar_open: bool,
    burn_into_frames: bool,
}

impl RecordAnnotOverlay {
    pub(super) fn new(
        rect: PhysicalRect,
        burn_bus: Arc<AnnotationBurnBus>,
        prefs: AnnotationPrefs,
    ) -> Self {
        #[cfg(target_os = "windows")]
        {
            Self {
                inner: win::WinAnnotController::new(rect, burn_bus, prefs),
                interactive: false,
                active_tool: ToolKind::Pen,
                style_bar_open: false,
                burn_into_frames: supports_exclude_from_capture(),
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (rect, burn_bus, prefs);
            Self {
                _phantom: (),
                interactive: false,
                active_tool: ToolKind::Pen,
                style_bar_open: false,
                burn_into_frames: supports_exclude_from_capture(),
            }
        }
    }

    pub(super) const fn should_burn_into_frames(&self) -> bool {
        self.burn_into_frames
    }

    pub(super) const fn is_interactive(&self) -> bool {
        self.interactive
    }

    pub(super) fn active_tool(&self) -> ToolKind {
        #[cfg(target_os = "windows")]
        if let Some(t) = self.inner.active_tool() {
            return t;
        }
        self.active_tool
    }

    pub(super) fn active_tool_key(&self) -> &'static str {
        tool_kind_key(Some(self.active_tool()))
    }

    pub(super) fn is_style_bar_open(&self) -> bool {
        #[cfg(target_os = "windows")]
        if let Some(open) = self.inner.is_style_bar_open() {
            return open;
        }
        self.style_bar_open
    }

    pub(super) fn can_undo(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.inner.can_undo()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    pub(super) fn has_renderables(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.inner.has_renderables()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    pub(super) fn set_interactive(&mut self, interactive: bool) {
        self.interactive = interactive;
        #[cfg(target_os = "windows")]
        self.inner.set_interactive(interactive);
    }

    pub(super) fn select_tool(&mut self, tool: ToolKind) {
        self.active_tool = tool;
        self.interactive = true;
        #[cfg(target_os = "windows")]
        self.inner.select_tool(tool);
    }

    pub(super) fn set_style_bar_open(&mut self, open: bool) {
        self.style_bar_open = open;
        if open {
            self.interactive = true;
        }
        #[cfg(target_os = "windows")]
        self.inner.set_style_bar_open(open);
    }

    pub(super) fn set_bar_rect(&mut self, bar: PhysicalRect) {
        #[cfg(target_os = "windows")]
        self.inner.set_bar_rect(bar);
        #[cfg(not(target_os = "windows"))]
        let _ = bar;
    }

    pub(super) fn undo(&mut self) {
        #[cfg(target_os = "windows")]
        self.inner.undo();
    }

    pub(super) fn clear(&mut self) {
        #[cfg(target_os = "windows")]
        self.inner.clear();
    }

    /// 导出最新标注样式偏好以便持久化至配置。
    pub(super) fn export_prefs(&self) -> Option<AnnotationPrefs> {
        #[cfg(target_os = "windows")]
        {
            self.inner.export_prefs()
        }
        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }
}

#[cfg(target_os = "windows")]
mod win;
#[cfg(target_os = "windows")]
mod wndproc;
