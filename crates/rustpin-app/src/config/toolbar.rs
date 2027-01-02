//! 截图 / 录屏 / 演示三套工具栏按钮顺序与显隐自定义配置及运行时同步模块。
//!
//! 职责：
//! - 统一定义截图（16 槽）、录屏标注排（12 槽）与演示画布（14 槽）工具栏的稳定配置键、图标索引与分组；
//! - 提供顺序归一化、显隐黑名单校验（保底保留至少 1 个可见按钮、兼容未来新增槽位）；
//! - 维护进程级运行时快照，供截图/演示布局与录屏悬浮条零锁读取。

use std::sync::{OnceLock, RwLock};

use crate::canvas::ToolKind;
use crate::session::ToolbarAction;

/// 支持自定义排序与显隐的三套工具栏类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolbarKind {
    Screenshot = 0,
    Record = 1,
    Demo = 2,
}

impl ToolbarKind {
    pub const fn from_index(idx: i32) -> Self {
        match idx {
            1 => Self::Record,
            2 => Self::Demo,
            _ => Self::Screenshot,
        }
    }

    pub const fn fallback_key(self) -> &'static str {
        match self {
            Self::Screenshot | Self::Demo => "copy",
            Self::Record => "pen",
        }
    }
}

/// 截图主工具栏默认按钮顺序（16 个槽位）。
pub const DEFAULT_TOOLBAR_ORDER: [&str; 16] = [
    "shape",
    "pen",
    "arrow",
    "text",
    "step",
    "mosaic",
    "eraser",
    "undo",
    "long_screenshot",
    "record_screen",
    "ocr",
    "translate",
    "pin",
    "save",
    "cancel",
    "copy",
];

/// 录屏工具栏标注区默认按钮顺序（11 个槽位；不含调色盘样式按钮）。
pub const DEFAULT_RECORD_TOOLBAR_ORDER: [&str; 11] = [
    "pointer", "pen", "shape", "arrow", "text", "undo", "clear", "polyline", "step", "mosaic",
    "eraser",
];

/// 录屏单排工具栏默认隐藏的低频标注按钮，默认仅展示最常用的 7 枚标注工具，保持单排紧凑。
pub const DEFAULT_RECORD_TOOLBAR_HIDDEN: [&str; 4] = ["polyline", "step", "mosaic", "eraser"];

/// 演示工具栏默认按钮顺序（14 个槽位）。
pub const DEFAULT_DEMO_TOOLBAR_ORDER: [&str; 14] = [
    "shape",
    "pen",
    "arrow",
    "text",
    "step",
    "mosaic",
    "eraser",
    "whiteboard",
    "clear",
    "undo",
    "pin",
    "save",
    "cancel",
    "copy",
];

/// 工具栏槽位静态元数据。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolbarSlotMeta {
    pub key: &'static str,
    pub label: &'static str,
    pub icon_id: i32,
    /// 逻辑分组编号：相邻可见按钮分组变化时自动插入竖向分隔线。
    pub group: u8,
    pub action: Option<ToolbarAction>,
}

pub const TOOLBAR_SLOTS: [ToolbarSlotMeta; 16] = [
    ToolbarSlotMeta {
        key: "shape",
        label: "几何图形 / 聚光灯",
        icon_id: 0,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Shape)),
    },
    ToolbarSlotMeta {
        key: "pen",
        label: "画笔 / 荧光笔",
        icon_id: 1,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Pen)),
    },
    ToolbarSlotMeta {
        key: "arrow",
        label: "箭头 / 折线",
        icon_id: 2,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Arrow)),
    },
    ToolbarSlotMeta {
        key: "text",
        label: "文本 / 水印",
        icon_id: 3,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Text)),
    },
    ToolbarSlotMeta {
        key: "step",
        label: "序列号",
        icon_id: 4,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Step)),
    },
    ToolbarSlotMeta {
        key: "mosaic",
        label: "马赛克",
        icon_id: 5,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Mosaic)),
    },
    ToolbarSlotMeta {
        key: "eraser",
        label: "橡皮擦",
        icon_id: 6,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Eraser)),
    },
    ToolbarSlotMeta {
        key: "undo",
        label: "撤销",
        icon_id: 7,
        group: 1,
        action: Some(ToolbarAction::Undo),
    },
    ToolbarSlotMeta {
        key: "long_screenshot",
        label: "长截图",
        icon_id: 8,
        group: 2,
        action: Some(ToolbarAction::LongScreenshot),
    },
    ToolbarSlotMeta {
        key: "record_screen",
        label: "录屏",
        icon_id: 9,
        group: 2,
        action: Some(ToolbarAction::RecordScreen),
    },
    ToolbarSlotMeta {
        key: "ocr",
        label: "识别文字",
        icon_id: 10,
        group: 2,
        action: Some(ToolbarAction::Ocr),
    },
    ToolbarSlotMeta {
        key: "translate",
        label: "翻译",
        icon_id: 11,
        group: 2,
        action: Some(ToolbarAction::Translate),
    },
    ToolbarSlotMeta {
        key: "pin",
        label: "贴图",
        icon_id: 12,
        group: 2,
        action: Some(ToolbarAction::Pin),
    },
    ToolbarSlotMeta {
        key: "save",
        label: "保存 / 快速保存",
        icon_id: 13,
        group: 2,
        action: Some(ToolbarAction::Save),
    },
    ToolbarSlotMeta {
        key: "cancel",
        label: "取消",
        icon_id: 14,
        group: 2,
        action: Some(ToolbarAction::Cancel),
    },
    ToolbarSlotMeta {
        key: "copy",
        label: "复制",
        icon_id: 15,
        group: 2,
        action: Some(ToolbarAction::Copy),
    },
];

pub const RECORD_TOOLBAR_SLOTS: [ToolbarSlotMeta; 11] = [
    ToolbarSlotMeta {
        key: "pointer",
        label: "操作桌面",
        icon_id: 16,
        group: 0,
        action: None,
    },
    ToolbarSlotMeta {
        key: "pen",
        label: "画笔",
        icon_id: 1,
        group: 1,
        action: Some(ToolbarAction::Tool(ToolKind::Pen)),
    },
    ToolbarSlotMeta {
        key: "shape",
        label: "形状",
        icon_id: 0,
        group: 1,
        action: Some(ToolbarAction::Tool(ToolKind::Shape)),
    },
    ToolbarSlotMeta {
        key: "arrow",
        label: "箭头",
        icon_id: 2,
        group: 1,
        action: Some(ToolbarAction::Tool(ToolKind::Arrow)),
    },
    ToolbarSlotMeta {
        key: "polyline",
        label: "折线",
        icon_id: 17,
        group: 1,
        action: Some(ToolbarAction::Tool(ToolKind::Polyline)),
    },
    ToolbarSlotMeta {
        key: "text",
        label: "文本",
        icon_id: 3,
        group: 1,
        action: Some(ToolbarAction::Tool(ToolKind::Text)),
    },
    ToolbarSlotMeta {
        key: "step",
        label: "序列号",
        icon_id: 4,
        group: 1,
        action: Some(ToolbarAction::Tool(ToolKind::Step)),
    },
    ToolbarSlotMeta {
        key: "mosaic",
        label: "马赛克",
        icon_id: 5,
        group: 1,
        action: Some(ToolbarAction::Tool(ToolKind::Mosaic)),
    },
    ToolbarSlotMeta {
        key: "eraser",
        label: "橡皮擦",
        icon_id: 6,
        group: 1,
        action: Some(ToolbarAction::Tool(ToolKind::Eraser)),
    },
    ToolbarSlotMeta {
        key: "undo",
        label: "撤销",
        icon_id: 7,
        group: 2,
        action: Some(ToolbarAction::Undo),
    },
    ToolbarSlotMeta {
        key: "clear",
        label: "清空",
        icon_id: 19,
        group: 2,
        action: Some(ToolbarAction::ClearCanvas),
    },
];

pub const DEMO_TOOLBAR_SLOTS: [ToolbarSlotMeta; 14] = [
    ToolbarSlotMeta {
        key: "shape",
        label: "几何图形 / 聚光灯",
        icon_id: 0,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Shape)),
    },
    ToolbarSlotMeta {
        key: "pen",
        label: "画笔 / 荧光笔",
        icon_id: 1,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Pen)),
    },
    ToolbarSlotMeta {
        key: "arrow",
        label: "箭头 / 折线",
        icon_id: 2,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Arrow)),
    },
    ToolbarSlotMeta {
        key: "text",
        label: "文本 / 水印",
        icon_id: 3,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Text)),
    },
    ToolbarSlotMeta {
        key: "step",
        label: "序列号",
        icon_id: 4,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Step)),
    },
    ToolbarSlotMeta {
        key: "mosaic",
        label: "马赛克",
        icon_id: 5,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Mosaic)),
    },
    ToolbarSlotMeta {
        key: "eraser",
        label: "橡皮擦",
        icon_id: 6,
        group: 0,
        action: Some(ToolbarAction::Tool(ToolKind::Eraser)),
    },
    ToolbarSlotMeta {
        key: "whiteboard",
        label: "白板切换",
        icon_id: 20,
        group: 1,
        action: Some(ToolbarAction::ToggleWhiteboard),
    },
    ToolbarSlotMeta {
        key: "clear",
        label: "清空画布",
        icon_id: 19,
        group: 1,
        action: Some(ToolbarAction::ClearCanvas),
    },
    ToolbarSlotMeta {
        key: "undo",
        label: "撤销",
        icon_id: 7,
        group: 1,
        action: Some(ToolbarAction::Undo),
    },
    ToolbarSlotMeta {
        key: "pin",
        label: "贴图",
        icon_id: 12,
        group: 2,
        action: Some(ToolbarAction::Pin),
    },
    ToolbarSlotMeta {
        key: "save",
        label: "保存 / 快速保存",
        icon_id: 13,
        group: 2,
        action: Some(ToolbarAction::Save),
    },
    ToolbarSlotMeta {
        key: "cancel",
        label: "取消",
        icon_id: 14,
        group: 2,
        action: Some(ToolbarAction::Cancel),
    },
    ToolbarSlotMeta {
        key: "copy",
        label: "复制",
        icon_id: 15,
        group: 2,
        action: Some(ToolbarAction::Copy),
    },
];

pub fn toolbar_slots_for(kind: ToolbarKind) -> &'static [ToolbarSlotMeta] {
    match kind {
        ToolbarKind::Screenshot => &TOOLBAR_SLOTS,
        ToolbarKind::Record => &RECORD_TOOLBAR_SLOTS,
        ToolbarKind::Demo => &DEMO_TOOLBAR_SLOTS,
    }
}

pub fn toolbar_slot_meta_for(kind: ToolbarKind, key: &str) -> Option<&'static ToolbarSlotMeta> {
    toolbar_slots_for(kind).iter().find(|m| m.key == key)
}

pub fn default_toolbar_order_for(kind: ToolbarKind) -> Vec<String> {
    match kind {
        ToolbarKind::Screenshot => DEFAULT_TOOLBAR_ORDER
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        ToolbarKind::Record => DEFAULT_RECORD_TOOLBAR_ORDER
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
        ToolbarKind::Demo => DEFAULT_DEMO_TOOLBAR_ORDER
            .iter()
            .map(|s| (*s).to_string())
            .collect(),
    }
}

pub fn default_toolbar_order() -> Vec<String> {
    default_toolbar_order_for(ToolbarKind::Screenshot)
}

pub fn default_record_toolbar_order() -> Vec<String> {
    default_toolbar_order_for(ToolbarKind::Record)
}

pub fn default_record_toolbar_hidden() -> Vec<String> {
    DEFAULT_RECORD_TOOLBAR_HIDDEN
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

pub fn default_demo_toolbar_order() -> Vec<String> {
    default_toolbar_order_for(ToolbarKind::Demo)
}

pub fn toolbar_action_group(action: ToolbarAction) -> u8 {
    match action {
        ToolbarAction::Tool(_) => 0,
        ToolbarAction::Undo | ToolbarAction::ToggleWhiteboard | ToolbarAction::ClearCanvas => 1,
        _ => 2,
    }
}

fn canonical_toolbar_key(kind: ToolbarKind, key: &str) -> &str {
    // 兼容旧配置：将已移除的 "copy_text" 原位映射为 "ocr"，保持「识别文字」在原有位置。
    if kind == ToolbarKind::Screenshot && key == "copy_text" {
        "ocr"
    } else {
        key
    }
}

/// 归一化指定工具栏按钮顺序：过滤无效与重复 key，并把缺失的默认按钮按原序追加到末尾。
pub fn normalize_toolbar_order_for(kind: ToolbarKind, raw: &[String]) -> Vec<String> {
    let slots = toolbar_slots_for(kind);
    let mut out = Vec::with_capacity(slots.len());
    for item in raw {
        let key = canonical_toolbar_key(kind, item.trim());
        if toolbar_slot_meta_for(kind, key).is_some()
            && !out.iter().any(|existing: &String| existing == key)
        {
            out.push(key.to_string());
        }
    }
    for slot in slots {
        if !out.iter().any(|existing| existing == slot.key) {
            out.push(slot.key.to_string());
        }
    }
    out
}

/// 归一化指定工具栏隐藏按钮集合：去重并保底至少保留 1 个可见按钮。
pub fn normalize_toolbar_hidden_for(
    kind: ToolbarKind,
    raw: &[String],
    order: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        let key = canonical_toolbar_key(kind, item.trim());
        if toolbar_slot_meta_for(kind, key).is_some()
            && !out.iter().any(|existing: &String| existing == key)
        {
            out.push(key.to_string());
        }
    }
    let visible_count = order
        .iter()
        .filter(|k| !out.iter().any(|h| h == k.as_str()))
        .count();
    if visible_count == 0 {
        out.retain(|k| k != kind.fallback_key());
    }
    out
}

pub fn normalize_toolbar_order(raw: &[String]) -> Vec<String> {
    normalize_toolbar_order_for(ToolbarKind::Screenshot, raw)
}

pub fn normalize_toolbar_hidden(raw: &[String], order: &[String]) -> Vec<String> {
    normalize_toolbar_hidden_for(ToolbarKind::Screenshot, raw, order)
}

/// 按当前顺序与隐藏集合计算截图/演示工具栏可见动作列表。
pub fn visible_toolbar_actions_for(
    kind: ToolbarKind,
    order: &[String],
    hidden: &[String],
) -> Vec<ToolbarAction> {
    let norm_order = normalize_toolbar_order_for(kind, order);
    let norm_hidden = normalize_toolbar_hidden_for(kind, hidden, &norm_order);
    norm_order
        .iter()
        .filter(|k| !norm_hidden.iter().any(|h| h == k.as_str()))
        .filter_map(|k| toolbar_slot_meta_for(kind, k).and_then(|m| m.action))
        .collect()
}

/// 按当前顺序与隐藏集合计算录屏工具栏标注排可见槽位元数据。
pub fn visible_record_toolbar_slots(order: &[String], hidden: &[String]) -> Vec<ToolbarSlotMeta> {
    let norm_order = normalize_toolbar_order_for(ToolbarKind::Record, order);
    let norm_hidden = normalize_toolbar_hidden_for(ToolbarKind::Record, hidden, &norm_order);
    norm_order
        .iter()
        .filter(|k| !norm_hidden.iter().any(|h| h == k.as_str()))
        .filter_map(|k| toolbar_slot_meta_for(ToolbarKind::Record, k).copied())
        .collect()
}

/// 将指定工具栏可见列表中的第 `from_vis` 个按钮移动到第 `to_vis` 个可见槽位。
pub fn move_visible_toolbar_item_for(
    kind: ToolbarKind,
    order: &mut Vec<String>,
    hidden: &[String],
    from_vis: usize,
    to_vis: usize,
) -> bool {
    *order = normalize_toolbar_order_for(kind, order);
    let vis_indices: Vec<usize> = order
        .iter()
        .enumerate()
        .filter(|(_, k)| !hidden.iter().any(|h| h == k.as_str()))
        .map(|(idx, _)| idx)
        .collect();
    if from_vis >= vis_indices.len() || to_vis >= vis_indices.len() || from_vis == to_vis {
        return false;
    }
    let from_pos = vis_indices[from_vis];
    let to_pos = vis_indices[to_vis];
    let moved = order.remove(from_pos);
    let insert_pos = to_pos.min(order.len());
    order.insert(insert_pos, moved);
    true
}

/// 切换指定工具栏中某个按钮的可见性；若隐藏后将导致无任何可见按钮则返回 `false`。
pub fn set_toolbar_item_visible_for(
    kind: ToolbarKind,
    order: &[String],
    hidden: &mut Vec<String>,
    key: &str,
    visible: bool,
) -> bool {
    if toolbar_slot_meta_for(kind, key).is_none() {
        return false;
    }
    if visible {
        let before = hidden.len();
        hidden.retain(|k| k != key);
        hidden.len() != before
    } else {
        if hidden.iter().any(|k| k == key) {
            return false;
        }
        let visible_count = order
            .iter()
            .filter(|k| !hidden.iter().any(|h| h == k.as_str()))
            .count();
        if visible_count <= 1 {
            return false;
        }
        hidden.push(key.to_string());
        true
    }
}

struct RuntimeToolbarLayouts {
    screenshot_actions: Vec<ToolbarAction>,
    record_slots: Vec<ToolbarSlotMeta>,
    demo_actions: Vec<ToolbarAction>,
}

static ACTIVE_TOOLBARS: OnceLock<RwLock<RuntimeToolbarLayouts>> = OnceLock::new();

fn toolbar_lock() -> &'static RwLock<RuntimeToolbarLayouts> {
    ACTIVE_TOOLBARS.get_or_init(|| {
        RwLock::new(RuntimeToolbarLayouts {
            screenshot_actions: TOOLBAR_SLOTS.iter().filter_map(|m| m.action).collect(),
            record_slots: visible_record_toolbar_slots(
                &default_record_toolbar_order(),
                &default_record_toolbar_hidden(),
            ),
            demo_actions: DEMO_TOOLBAR_SLOTS.iter().filter_map(|m| m.action).collect(),
        })
    })
}

/// 将配置中的三套工具栏顺序与显隐同步至全局运行时快照。
pub fn sync_runtime_toolbar_layouts(
    screenshot_order: &[String],
    screenshot_hidden: &[String],
    record_order: &[String],
    record_hidden: &[String],
    demo_order: &[String],
    demo_hidden: &[String],
) {
    let ss =
        visible_toolbar_actions_for(ToolbarKind::Screenshot, screenshot_order, screenshot_hidden);
    let rec = visible_record_toolbar_slots(record_order, record_hidden);
    let demo = visible_toolbar_actions_for(ToolbarKind::Demo, demo_order, demo_hidden);
    if let Ok(mut guard) = toolbar_lock().write() {
        guard.screenshot_actions = ss;
        guard.record_slots = rec;
        guard.demo_actions = demo;
    }
}

/// 读取当前生效的截图主工具栏可见按钮顺序。
pub fn current_toolbar_visible_actions() -> Vec<ToolbarAction> {
    toolbar_lock()
        .read()
        .map(|g| g.screenshot_actions.clone())
        .unwrap_or_else(|_| TOOLBAR_SLOTS.iter().filter_map(|m| m.action).collect())
}

/// 读取当前生效的录屏工具栏标注区可见按钮列表。
pub fn current_record_toolbar_visible_slots() -> Vec<ToolbarSlotMeta> {
    toolbar_lock()
        .read()
        .map(|g| g.record_slots.clone())
        .unwrap_or_else(|_| {
            visible_record_toolbar_slots(
                &default_record_toolbar_order(),
                &default_record_toolbar_hidden(),
            )
        })
}

/// 读取当前生效的演示画布工具栏可见按钮顺序。
pub fn current_demo_toolbar_visible_actions() -> Vec<ToolbarAction> {
    toolbar_lock()
        .read()
        .map(|g| g.demo_actions.clone())
        .unwrap_or_else(|_| DEMO_TOOLBAR_SLOTS.iter().filter_map(|m| m.action).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_preserves_custom_order_and_appends_missing_keys() {
        let raw = vec!["copy".into(), "pin".into(), "invalid".into(), "copy".into()];
        let norm = normalize_toolbar_order(&raw);
        assert_eq!(norm.len(), DEFAULT_TOOLBAR_ORDER.len());
        assert_eq!(norm[0], "copy");
        assert_eq!(norm[1], "pin");
        assert_eq!(norm[2], "shape");

        // 旧配置中的 "copy_text" 应原位迁移为 "ocr"，避免掉到工具栏末尾
        let legacy: Vec<String> = vec![
            "shape",
            "copy_text",
            "translate",
            "pin",
            "save",
            "cancel",
            "copy",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let migrated = normalize_toolbar_order(&legacy);
        assert_eq!(migrated[1], "ocr");
        assert_eq!(migrated[2], "translate");
        // 若已显式包含 "ocr"，不重复插入
        let both = vec!["ocr".into(), "copy_text".into(), "translate".into()];
        let deduped = normalize_toolbar_order(&both);
        assert_eq!(deduped.iter().filter(|k| k.as_str() == "ocr").count(), 1);
    }

    #[test]
    fn move_visible_item_reorders_around_hidden_slots() {
        let mut order = default_toolbar_order();
        let hidden = vec!["pen".into()];
        assert!(move_visible_toolbar_item_for(
            ToolbarKind::Screenshot,
            &mut order,
            &hidden,
            14,
            0
        ));
        let vis = visible_toolbar_actions_for(ToolbarKind::Screenshot, &order, &hidden);
        assert_eq!(vis[0], ToolbarAction::Copy);
        assert_eq!(vis[1], ToolbarAction::Tool(ToolKind::Shape));
        assert_eq!(vis[2], ToolbarAction::Tool(ToolKind::Arrow));
    }

    #[test]
    fn hide_guards_against_empty_toolbar() {
        let order = default_toolbar_order();
        let mut hidden: Vec<String> = DEFAULT_TOOLBAR_ORDER[..DEFAULT_TOOLBAR_ORDER.len() - 1]
            .iter()
            .map(|s| (*s).into())
            .collect();
        assert!(!set_toolbar_item_visible_for(
            ToolbarKind::Screenshot,
            &order,
            &mut hidden,
            "copy",
            false
        ));
        assert!(set_toolbar_item_visible_for(
            ToolbarKind::Screenshot,
            &order,
            &mut hidden,
            "pin",
            true
        ));
        assert!(set_toolbar_item_visible_for(
            ToolbarKind::Screenshot,
            &order,
            &mut hidden,
            "copy",
            false
        ));
    }

    #[test]
    fn record_and_demo_toolbars_normalize_and_reorder() {
        let mut rec_order = default_record_toolbar_order();
        let mut rec_hidden = vec!["polyline".into()];
        assert!(move_visible_toolbar_item_for(
            ToolbarKind::Record,
            &mut rec_order,
            &rec_hidden,
            1,
            0
        ));
        let vis = visible_record_toolbar_slots(&rec_order, &rec_hidden);
        assert_eq!(vis[0].key, "pen");
        assert_eq!(vis[1].key, "pointer");
        assert!(!vis.iter().any(|s| s.key == "polyline"));
        assert!(set_toolbar_item_visible_for(
            ToolbarKind::Record,
            &rec_order,
            &mut rec_hidden,
            "polyline",
            true
        ));

        let demo_vis = visible_toolbar_actions_for(
            ToolbarKind::Demo,
            &default_demo_toolbar_order(),
            &["whiteboard".into()],
        );
        assert_eq!(demo_vis.len(), DEFAULT_DEMO_TOOLBAR_ORDER.len() - 1);
        assert!(!demo_vis.contains(&ToolbarAction::ToggleWhiteboard));
    }
}
