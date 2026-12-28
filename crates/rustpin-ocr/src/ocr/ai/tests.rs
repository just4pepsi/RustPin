//! AI OCR 与 HTTP/JSON/代理工具单元测试。

use super::http::*;

#[test]
fn windows_proxy_parser_handles_plain_per_scheme_and_override() {
    assert_eq!(
        parse_windows_proxy_server("127.0.0.1:7890", "", true, "api.deepseek.com"),
        Some("http://127.0.0.1:7890".to_string())
    );
    assert_eq!(
        parse_windows_proxy_server(
            "http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:7892",
            "localhost;127.*;*.local;<local>",
            true,
            "api.openai.com"
        ),
        Some("http://127.0.0.1:7891".to_string())
    );
    // 本机与绕过列表内的地址不走代理
    assert_eq!(
        parse_windows_proxy_server("127.0.0.1:7890", "", false, "localhost"),
        None
    );
    assert_eq!(
        parse_windows_proxy_server(
            "127.0.0.1:7890",
            "*.internal.lan;<local>",
            true,
            "ollama.internal.lan"
        ),
        None
    );
    assert_eq!(
        parse_windows_proxy_server("127.0.0.1:7890", "<local>", false, "intranet"),
        None
    );
}
