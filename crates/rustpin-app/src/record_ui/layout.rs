//! 区域录屏浮动工具栏与选项弹层的纯跨平台数据定义与文案映射。

use rustpin_recorder::AudioSource;

pub(super) const DELAY_PRESETS: [u32; 6] = [0, 1, 2, 3, 5, 10];
pub(super) const DELAY_LABELS: [&str; 6] = ["无延迟", "-1s", "-2s", "-3s", "-5s", "-10s"];
pub(super) const FORMAT_LABELS: [&str; 2] = ["MP4", "GIF"];
pub(super) const FORMAT_SHORT_LABELS: [&str; 2] = ["MP4", "GIF"];
pub(super) const FPS_PRESETS: [u32; 4] = [15, 24, 30, 60];
pub(super) const FPS_LABELS: [&str; 4] = ["15FPS", "24FPS", "30FPS", "60FPS"];

/// 将系统声音与麦克风双独立图标开关状态映射为底层录制音频源。
pub(super) const fn audio_source_from_flags(system: bool, mic: bool) -> AudioSource {
    match (system, mic) {
        (false, false) => AudioSource::None,
        (true, false) => AudioSource::System,
        (false, true) => AudioSource::Microphone,
        (true, true) => AudioSource::Both,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RecordPopupKind {
    Delay = 0,
    Format = 1,
    Fps = 2,
}

impl RecordPopupKind {
    pub(super) const fn title(self) -> &'static str {
        match self {
            Self::Delay => "录制延迟",
            Self::Format => "导出格式",
            Self::Fps => "录制帧率",
        }
    }

    pub(super) const fn items(self) -> &'static [&'static str] {
        match self {
            Self::Delay => &DELAY_LABELS,
            Self::Format => &FORMAT_LABELS,
            Self::Fps => &FPS_LABELS,
        }
    }

    pub(super) const fn card_width(self) -> f32 {
        match self {
            Self::Delay | Self::Format | Self::Fps => 116.0,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mp4_format_label_has_no_codec_suffix() {
        assert_eq!(FORMAT_LABELS, ["MP4", "GIF"]);
        assert!(!FORMAT_LABELS[0].contains("H.264"));
        assert!(!FORMAT_LABELS[0].contains("265"));
    }

    #[test]
    fn record_config_defaults_and_toml_roundtrip() {
        let mut cfg = crate::config::AppConfig::default();
        assert_eq!(cfg.record_delay_secs, 0);
        assert_eq!(cfg.record_format, "mp4");
        assert_eq!(cfg.record_fps, 60);
        assert!(cfg.record_system_audio);
        assert!(!cfg.record_mic_audio);
        assert!(cfg.record_show_input_hud);

        cfg.record_delay_secs = 5;
        cfg.record_format = "gif".into();
        cfg.record_fps = 24;
        cfg.record_system_audio = false;
        cfg.record_mic_audio = true;
        cfg.record_show_input_hud = false;

        let toml = cfg.to_toml_string();
        let parsed = crate::config::AppConfig::from_toml_str(&toml);
        assert_eq!(parsed.record_delay_secs, 5);
        assert_eq!(parsed.record_format, "gif");
        assert_eq!(parsed.record_fps, 24);
        assert!(!parsed.record_system_audio);
        assert!(parsed.record_mic_audio);
        assert!(!parsed.record_show_input_hud);
    }

    #[test]
    fn dual_audio_icons_map_to_expected_audio_source() {
        assert_eq!(audio_source_from_flags(false, false), AudioSource::None);
        assert_eq!(audio_source_from_flags(true, false), AudioSource::System);
        assert_eq!(
            audio_source_from_flags(false, true),
            AudioSource::Microphone
        );
        assert_eq!(audio_source_from_flags(true, true), AudioSource::Both);
    }
}
