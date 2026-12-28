//! 蒙层键盘输入快捷键单元测试。

use super::keyboard::is_history_shortcut_char;

#[test]
fn history_shortcut_accepts_english_and_chinese_punctuation() {
    for ch in [',', '，', '.', '。', '．'] {
        assert!(is_history_shortcut_char(ch), "expected {ch:?} to match");
    }
    for ch in ['<', '《', '>', '》', '、', 'a', ' '] {
        assert!(
            !is_history_shortcut_char(ch),
            "expected {ch:?} not to match"
        );
    }
}
