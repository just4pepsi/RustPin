//! 各云端/开放平台机器翻译后端实现。

pub(super) mod cloud;
pub(super) mod more;

pub use cloud::{BaiduTranslator, DeepLTranslator, TencentTranslator};
pub use more::{MicrosoftTranslator, VolcanoTranslator, YoudaoTranslator};
