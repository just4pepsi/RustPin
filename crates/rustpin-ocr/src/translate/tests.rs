//! 翻译引擎单元测试。

use super::providers::cloud::*;
use super::providers::more::*;

use super::*;

#[test]
fn language_catalog_search_and_normalization_work() {
    assert!(translation_languages().len() >= 30);
    assert_eq!(normalize_language_code("zh"), "zh-CN");
    assert_eq!(normalize_language_code("zh-hant"), "zh-TW");
    assert_eq!(normalize_language_code("JP"), "ja");
    assert_eq!(normalize_language_code("unknown-xx"), "auto");

    let by_zh = filter_languages("法语", true);
    assert!(by_zh.iter().any(|l| l.code == "fr"));

    let by_en = filter_languages("japanese", false);
    assert!(by_en.iter().any(|l| l.code == "ja"));

    let by_pinyin = filter_languages("xibanya", true);
    assert!(by_pinyin.iter().any(|l| l.code == "es"));

    assert_eq!(language_display_label("auto", true), "自动（中英互译）");
    assert_eq!(language_display_label("auto", false), "自动检测");
}

#[test]
fn provider_language_mappings_cover_extended_languages() {
    assert_eq!(map_deepl_target_lang("zh-TW"), "ZH-HANT");
    assert_eq!(map_deepl_target_lang("pt-BR"), "PT-BR");
    assert_eq!(map_deepl_source_lang("auto"), None);
    assert_eq!(map_deepl_source_lang("zh-CN"), Some("ZH"));

    assert_eq!(map_baidu_lang("zh-TW"), "cht");
    assert_eq!(map_baidu_lang("fr"), "fra");
    assert_eq!(map_baidu_lang("es"), "spa");
    assert_eq!(map_baidu_source_lang("auto"), "auto");

    assert_eq!(map_tencent_lang("ja"), "ja");
    assert_eq!(map_tencent_lang("ko"), "ko");
    assert_eq!(map_tencent_lang("zh-TW"), "zh-TW");

    assert_eq!(map_youdao_lang("zh-CN"), "zh-CHS");
    assert_eq!(map_youdao_lang("zh-TW"), "zh-CHT");
    assert_eq!(map_youdao_lang("fil"), "tl");

    assert_eq!(map_volcano_lang("no"), "nb");
    assert_eq!(map_microsoft_lang("zh-TW"), "zh-Hant");
    assert_eq!(map_microsoft_lang("pt"), "pt-pt");
    assert_eq!(map_microsoft_lang("pt-BR"), "pt");
}
