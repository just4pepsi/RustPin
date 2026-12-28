//! 翻译语言清单、名称查找、代码规范化与搜索筛选。

/// 翻译语言元信息（统一用于设置页、快捷翻译弹窗搜索筛选及多引擎代码映射）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LanguageOption {
    /// 规范语言代码（如 `"auto"` / `"zh-CN"` / `"zh-TW"` / `"en"` / `"ja"`）
    pub code: &'static str,
    /// 中文展示名称（如 `"简体中文"` / `"英语"`）
    pub name_zh: &'static str,
    /// 英文展示名称（如 `"Chinese (Simplified)"` / `"English"`）
    pub name_en: &'static str,
    /// 拼音与常用别名检索关键词（空格分隔，纯 ASCII 小写）
    pub keywords: &'static str,
}

impl LanguageOption {
    /// 目标语言选择器中的展示文本（`auto` 显式标注「自动（中英互译）」，其余显示中文名）。
    pub const fn display_label(self, for_target: bool) -> &'static str {
        if self.is_auto() {
            if for_target {
                "自动（中英互译）"
            } else {
                "自动检测"
            }
        } else {
            self.name_zh
        }
    }

    pub const fn is_auto(self) -> bool {
        self.code.len() == 4
            && self.code.as_bytes()[0] == b'a'
            && self.code.as_bytes()[1] == b'u'
            && self.code.as_bytes()[2] == b't'
            && self.code.as_bytes()[3] == b'o'
    }
}

/// 全量支持的翻译语言列表（覆盖主流亚洲、欧洲与中东语种）。
pub const TRANSLATION_LANGUAGES: &[LanguageOption] = &[
    LanguageOption {
        code: "auto",
        name_zh: "自动检测",
        name_en: "Auto Detect",
        keywords: "auto zidong zhongying huyi",
    },
    LanguageOption {
        code: "zh-CN",
        name_zh: "简体中文",
        name_en: "Chinese (Simplified)",
        keywords: "zh zh-cn zh-hans cn zhongwen jianti hanyu",
    },
    LanguageOption {
        code: "zh-TW",
        name_zh: "繁体中文",
        name_en: "Chinese (Traditional)",
        keywords: "zh-tw zh-hant cht tw hk fanti zhongwen",
    },
    LanguageOption {
        code: "en",
        name_zh: "英语",
        name_en: "English",
        keywords: "en eng english yingyu yingwen",
    },
    LanguageOption {
        code: "ja",
        name_zh: "日语",
        name_en: "Japanese",
        keywords: "ja jp jpn japanese riyu riwen",
    },
    LanguageOption {
        code: "ko",
        name_zh: "韩语",
        name_en: "Korean",
        keywords: "ko kr kor korean hanyu hanwen",
    },
    LanguageOption {
        code: "fr",
        name_zh: "法语",
        name_en: "French",
        keywords: "fr fra french fayu fawen",
    },
    LanguageOption {
        code: "de",
        name_zh: "德语",
        name_en: "German",
        keywords: "de deu german deyu dewen",
    },
    LanguageOption {
        code: "es",
        name_zh: "西班牙语",
        name_en: "Spanish",
        keywords: "es spa spanish xibanya xiyu",
    },
    LanguageOption {
        code: "ru",
        name_zh: "俄语",
        name_en: "Russian",
        keywords: "ru rus russian eyu ewen",
    },
    LanguageOption {
        code: "pt",
        name_zh: "葡萄牙语",
        name_en: "Portuguese",
        keywords: "pt por portuguese putaoya puyu",
    },
    LanguageOption {
        code: "pt-BR",
        name_zh: "葡萄牙语（巴西）",
        name_en: "Portuguese (Brazil)",
        keywords: "pt-br brazil baxi putaoya",
    },
    LanguageOption {
        code: "it",
        name_zh: "意大利语",
        name_en: "Italian",
        keywords: "it ita italian yidali yiyu",
    },
    LanguageOption {
        code: "ar",
        name_zh: "阿拉伯语",
        name_en: "Arabic",
        keywords: "ar ara arabic alabo ayu",
    },
    LanguageOption {
        code: "th",
        name_zh: "泰语",
        name_en: "Thai",
        keywords: "th tha thai taiyu taiwen",
    },
    LanguageOption {
        code: "vi",
        name_zh: "越南语",
        name_en: "Vietnamese",
        keywords: "vi vie vietnamese yuenan yueyu",
    },
    LanguageOption {
        code: "id",
        name_zh: "印尼语",
        name_en: "Indonesian",
        keywords: "id ind indonesian yinni yindunixiya",
    },
    LanguageOption {
        code: "ms",
        name_zh: "马来语",
        name_en: "Malay",
        keywords: "ms may malay malai",
    },
    LanguageOption {
        code: "nl",
        name_zh: "荷兰语",
        name_en: "Dutch",
        keywords: "nl nld dutch helan",
    },
    LanguageOption {
        code: "pl",
        name_zh: "波兰语",
        name_en: "Polish",
        keywords: "pl pol polish bolan",
    },
    LanguageOption {
        code: "tr",
        name_zh: "土耳其语",
        name_en: "Turkish",
        keywords: "tr tur turkish tuerqi",
    },
    LanguageOption {
        code: "hi",
        name_zh: "印地语",
        name_en: "Hindi",
        keywords: "hi hin hindi yindi yindu",
    },
    LanguageOption {
        code: "uk",
        name_zh: "乌克兰语",
        name_en: "Ukrainian",
        keywords: "uk ukr ukrainian wukelan",
    },
    LanguageOption {
        code: "cs",
        name_zh: "捷克语",
        name_en: "Czech",
        keywords: "cs ces czech jieke",
    },
    LanguageOption {
        code: "sv",
        name_zh: "瑞典语",
        name_en: "Swedish",
        keywords: "sv swe swedish ruidian",
    },
    LanguageOption {
        code: "da",
        name_zh: "丹麦语",
        name_en: "Danish",
        keywords: "da dan danish danmai",
    },
    LanguageOption {
        code: "fi",
        name_zh: "芬兰语",
        name_en: "Finnish",
        keywords: "fi fin finnish fenlan",
    },
    LanguageOption {
        code: "no",
        name_zh: "挪威语",
        name_en: "Norwegian",
        keywords: "no nb nor norwegian nuowei",
    },
    LanguageOption {
        code: "el",
        name_zh: "希腊语",
        name_en: "Greek",
        keywords: "el ell greek xila",
    },
    LanguageOption {
        code: "he",
        name_zh: "希伯来语",
        name_en: "Hebrew",
        keywords: "he heb iw hebrew xibolai",
    },
    LanguageOption {
        code: "ro",
        name_zh: "罗马尼亚语",
        name_en: "Romanian",
        keywords: "ro rom ron romanian luomaniya",
    },
    LanguageOption {
        code: "hu",
        name_zh: "匈牙利语",
        name_en: "Hungarian",
        keywords: "hu hun hungarian xiongyali",
    },
    LanguageOption {
        code: "bg",
        name_zh: "保加利亚语",
        name_en: "Bulgarian",
        keywords: "bg bul bulgarian baojialiya",
    },
    LanguageOption {
        code: "sk",
        name_zh: "斯洛伐克语",
        name_en: "Slovak",
        keywords: "sk slk slovak siluofake",
    },
    LanguageOption {
        code: "fil",
        name_zh: "菲律宾语",
        name_en: "Filipino",
        keywords: "fil tl tagalog filipino feilvbin",
    },
    LanguageOption {
        code: "yue",
        name_zh: "粤语",
        name_en: "Cantonese",
        keywords: "yue cantonese yueyu guangdong",
    },
];

/// 返回全部受支持的翻译语言列表。
pub fn translation_languages() -> &'static [LanguageOption] {
    TRANSLATION_LANGUAGES
}

/// 将任意大小写或旧版别名规范化为内置标准语言代码；未知代码返回 `None`。
pub fn find_language(code: &str) -> Option<&'static LanguageOption> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Some(&TRANSLATION_LANGUAGES[0]);
    }
    let lower = trimmed.to_ascii_lowercase();
    let canonical = match lower.as_str() {
        "auto" => "auto",
        "zh" | "zh-cn" | "zh-hans" | "zh-chs" => "zh-CN",
        "zh-tw" | "zh-hant" | "zh-cht" | "cht" => "zh-TW",
        "jp" => "ja",
        "kr" | "kor" => "ko",
        "fra" => "fr",
        "spa" => "es",
        "ara" => "ar",
        "vie" => "vi",
        "may" => "ms",
        "ukr" => "uk",
        "swe" => "sv",
        "dan" => "da",
        "fin" => "fi",
        "nb" | "nor" => "no",
        "heb" | "iw" => "he",
        "rom" => "ro",
        "bul" => "bg",
        "tl" => "fil",
        _ => trimmed,
    };
    TRANSLATION_LANGUAGES
        .iter()
        .find(|opt| opt.code.eq_ignore_ascii_case(canonical))
}

/// 规范化语言代码，未知值回退到 `"auto"`。
pub fn normalize_language_code(code: &str) -> &'static str {
    find_language(code).map_or("auto", |opt| opt.code)
}

/// 获取指定语言代码面向界面的展示文案。
pub fn language_display_label(code: &str, for_target: bool) -> &'static str {
    find_language(code)
        .unwrap_or(&TRANSLATION_LANGUAGES[0])
        .display_label(for_target)
}

/// 按中文名、英文名、标准代码及拼音关键词实时筛选语言列表（空查询返回全量）。
pub fn filter_languages(query: &str, for_target: bool) -> Vec<&'static LanguageOption> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return TRANSLATION_LANGUAGES.iter().collect();
    }
    TRANSLATION_LANGUAGES
        .iter()
        .filter(|opt| {
            opt.display_label(for_target).to_lowercase().contains(&q)
                || opt.name_zh.to_lowercase().contains(&q)
                || opt.name_en.to_lowercase().contains(&q)
                || opt.code.to_lowercase().contains(&q)
                || opt.keywords.contains(&q)
        })
        .collect()
}
