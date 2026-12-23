//! 区域录屏浮动工具栏与选项弹层的纯跨平台数据定义与文案映射。

pub(super) const DELAY_PRESETS: [u32; 6] = [0, 1, 2, 3, 5, 10];
pub(super) const DELAY_LABELS: [&str; 6] = ["无延迟", "-1s", "-2s", "-3s", "-5s", "-10s"];
pub(super) const FORMAT_LABELS: [&str; 2] = ["MP4 (H.264)", "GIF 动图"];
pub(super) const FORMAT_SHORT_LABELS: [&str; 2] = ["MP4", "GIF"];
pub(super) const FPS_PRESETS: [u32; 4] = [15, 24, 30, 60];
pub(super) const FPS_LABELS: [&str; 4] = ["15FPS", "24FPS", "30FPS", "60FPS"];
pub(super) const AUDIO_LABELS: [&str; 4] = ["不录制声音", "系统声音", "麦克风", "系统 + 麦克风"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RecordPopupKind {
    Delay = 0,
    Format = 1,
    Fps = 2,
    Audio = 3,
}

impl RecordPopupKind {
    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::Delay => "录制延迟",
            Self::Format => "导出格式",
            Self::Fps => "录制帧率",
            Self::Audio => "声音采集",
        }
    }

    pub(super) const fn items(self) -> &'static [&'static str] {
        match self {
            Self::Delay => &DELAY_LABELS,
            Self::Format => &FORMAT_LABELS,
            Self::Fps => &FPS_LABELS,
            Self::Audio => &AUDIO_LABELS,
        }
    }

    pub(super) const fn card_width(self) -> f32 {
        match self {
            Self::Delay | Self::Fps => 116.0,
            Self::Format => 136.0,
            Self::Audio => 148.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RecordPhase {
    Idle,
    Countdown(u32),
    Recording,
    Paused,
}

impl RecordPhase {
    pub(super) const fn code(self) -> i32 {
        match self {
            Self::Idle => 0,
            Self::Countdown(_) => 1,
            Self::Recording => 2,
            Self::Paused => 3,
        }
    }
}

pub(super) fn format_elapsed(secs: u32) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}
