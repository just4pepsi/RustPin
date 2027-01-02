//! 历史记录保留时长与过期清理单元测试。

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use rustpin_core::{CapturedFrame, PhysicalRect};

use crate::config::HistoryRetention;

use super::{HistoryCategory, HistoryStore};

fn dummy_frame() -> CapturedFrame {
    CapturedFrame::new(PhysicalRect::new(0, 0, 2, 2), vec![0xFF; 16]).expect("valid 2x2 frame")
}

#[test]
fn prune_older_than_removes_expired_internal_files_and_keeps_external_video() {
    let base = std::env::temp_dir().join(format!(
        "rustpin-hist-prune-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let root = base.join("history");
    let external_dir = base.join("videos");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&external_dir).unwrap();

    let ext_video = external_dir.join("clip.mp4");
    fs::write(&ext_video, b"fake-mp4-data").unwrap();

    let mut store = HistoryStore::open(root.clone());
    let old_shot = store
        .record_frame(&dummy_frame(), HistoryCategory::Screenshot, "截图")
        .unwrap();
    let old_video = store
        .record_video(&ext_video, 3_000, 1024, 90, None)
        .unwrap();
    let recent_clip = store
        .record_clipboard_text("recent clipboard text")
        .unwrap()
        .unwrap();

    // 人为调整时间戳：两条旧记录设为 10 天前，一条新记录设为当前时间。
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for entry in &mut store.entries {
        if entry.id == old_shot.id || entry.id == old_video.id {
            entry.timestamp = now.saturating_sub(10 * 86_400);
        } else if entry.id == recent_clip.id {
            entry.timestamp = now;
        }
    }
    store.save_index();

    assert!(!store.has_expired(HistoryRetention::Forever));
    assert!(!store.has_expired(HistoryRetention::Days30));
    assert!(store.has_expired(HistoryRetention::Days7));

    // 永久保留不清理任何条目。
    assert_eq!(store.prune_expired(HistoryRetention::Forever), 0);
    assert_eq!(store.entries().len(), 3);

    // 30 天保留不清理 10 天前的条目。
    assert_eq!(store.prune_expired(HistoryRetention::Days30), 0);
    assert_eq!(store.entries().len(), 3);

    // 7 天保留清理两条 10 天前条目，并保留近期剪贴板与外部视频文件。
    assert_eq!(store.prune_expired(HistoryRetention::Days7), 2);
    assert_eq!(store.entries().len(), 1);
    assert_eq!(store.entries()[0].id, recent_clip.id);
    assert!(!old_shot.path.exists());
    assert!(recent_clip.path.exists());
    assert!(ext_video.exists(), "过期清理绝不能删除外部录屏成品文件");

    // 重新从磁盘加载验证索引已原子更新。
    let reloaded = HistoryStore::open(root);
    assert_eq!(reloaded.entries().len(), 1);
    assert_eq!(reloaded.entries()[0].id, recent_clip.id);

    let _ = fs::remove_dir_all(&base);
}
