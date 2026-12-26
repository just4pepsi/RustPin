//! 多引擎文字识别（OCR）、二维码解码与多协议翻译核心库。

pub mod ocr;
pub mod qr;
mod sha256;
pub mod translate;

pub use ocr::{
    create_engine, detect_local_ocr_paths, model_download_urls, model_file_names, AiApiProtocol,
    AiVisionOcrConfig, AiVisionOcrEngine, DetectedLocalOcr, LocalOcrConfig, LocalOcrEngine,
    OcrConfig, OcrEngine, OcrError, OcrLine, OcrManager, OcrProviderKind, OcrResult, OcrWord,
    PpOcrConfig, PpOcrEngine, WindowsOcrConfig, WindowsOcrEngine,
};
pub use qr::{decode_qr_bgra, is_safe_http_url, QrDetection};
pub use translate::{
    auto_target_lang, create_translator, filter_languages, find_language, language_display_label,
    normalize_language_code, ocr_and_translate, resolve_target_lang, test_translation,
    translate_text_with_langs, translate_with_config, translation_languages, AiTranslator,
    AiTranslatorConfig, BaiduTranslator, DeepLTranslator, LanguageOption, MicrosoftTranslator,
    TencentTranslator, TranslateError, TranslateLine, TranslateRequest, TranslateResult,
    TranslationConfig, TranslationProviderKind, Translator, TranslatorKind, VolcanoTranslator,
    YoudaoTranslator, TRANSLATION_LANGUAGES,
};
