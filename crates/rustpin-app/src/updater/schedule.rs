//! 自动更新的墙上时钟调度、退避与版本忽略判定。

use std::time::{SystemTime, UNIX_EPOCH};

pub const HOUR: u64 = 60 * 60;
/// 关闭或超时收起更新提示卡片后的默认冷却时长（24 小时）。
pub const SNOOZE_DURATION_SECS: u64 = 24 * HOUR;

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

pub fn interval_seconds(interval: &str) -> Option<u64> {
    match interval {
        "daily" => Some(24 * HOUR),
        "weekly" => Some(7 * 24 * HOUR),
        _ => None,
    }
}

/// 为同一检查周期产生稳定的 0–60 分钟抖动，重启不会反复改变到期时间。
pub fn jitter_seconds(last_check: u64) -> u64 {
    let mut value = last_check ^ 0x9E37_79B9_7F4A_7C15;
    value ^= value >> 30;
    value = value.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^= value >> 31;
    value % (60 * 60 + 1)
}

pub fn is_due(now: u64, last_check: u64, retry_at: u64, interval: &str) -> bool {
    if interval == "manual" {
        return false;
    }
    if retry_at > 0 {
        return now >= retry_at;
    }
    if last_check == 0 {
        return true;
    }
    interval_seconds(interval).is_some_and(|period| {
        now.saturating_sub(last_check) >= period.saturating_add(jitter_seconds(last_check))
    })
}

/// 退避顺序为 1 小时、4 小时，后续失败则返回正常检查周期。
pub fn retry_delay(failures: u8, interval: &str, last_check: u64) -> u64 {
    match failures {
        0 | 1 => HOUR,
        2 => 4 * HOUR,
        _ => interval_seconds(interval).unwrap_or(24 * HOUR) + jitter_seconds(last_check),
    }
}

pub fn should_suppress_version(skipped: &str, latest: &str) -> bool {
    if skipped.is_empty() {
        return false;
    }
    match (
        crate::updater::parse_semver(skipped),
        crate::updater::parse_semver(latest),
    ) {
        (Some(old), Some(new)) => new <= old,
        _ => skipped == latest,
    }
}

/// 判断某个版本当前是否处于「24 小时内不再弹窗」的冷却窗口。
pub fn is_snoozed(now: u64, snoozed_version: &str, snooze_until: u64, latest: &str) -> bool {
    if snoozed_version.is_empty() || snooze_until == 0 || now >= snooze_until {
        return false;
    }
    should_suppress_version(snoozed_version, latest)
}

#[cfg(test)]
mod tests {
    use super::{is_snoozed, SNOOZE_DURATION_SECS};

    #[test]
    fn snooze_blocks_same_or_older_version_until_expiry() {
        let now = 1_700_000_000;
        let until = now + SNOOZE_DURATION_SECS;
        assert!(is_snoozed(now + 100, "v1.1.0", until, "v1.1.0"));
        assert!(is_snoozed(now + 100, "v1.1.0", until, "v1.0.9"));
        assert!(!is_snoozed(now + 100, "v1.1.0", until, "v1.2.0"));
        assert!(!is_snoozed(until, "v1.1.0", until, "v1.1.0"));
        assert!(!is_snoozed(now, "", until, "v1.1.0"));
    }
}
