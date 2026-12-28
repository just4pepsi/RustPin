//! 录屏键鼠 HUD 异步状态机与原生分层渲染模块。

pub(super) mod render;
pub(super) mod state;

pub(super) use render::{draw_hud_onto_frame, HudGlyphCache, InputHudOverlay};
pub(super) use state::{InputHudShared, LowLevelInputHook};
