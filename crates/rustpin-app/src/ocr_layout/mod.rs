//! 截图内联 OCR 浮层与独立翻译窗口共用的纯跨平台核心引擎（零 Win32 依赖）。
//!
//! - [`selection`]：逐字流式划选、阅读顺序排序、连续高亮条与光标命中；
//! - [`trans_layout`]：严格限制在选区/图像边界内的无边框译文排版与内部滚动渲染。

pub(crate) mod selection;
pub(crate) mod trans_layout;

#[cfg(test)]
mod tests;

pub(crate) use selection::OcrTextFlow;
pub(crate) use trans_layout::TransCanvasLayout;
