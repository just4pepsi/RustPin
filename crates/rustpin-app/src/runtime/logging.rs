//! 零外部依赖的轻量级 `tracing` 日志订阅器模块。
//!
//! - Debug 构建：输出 `INFO/WARN/ERROR` 到标准错误，同时将 `WARN/ERROR` 追加写入 `<data_dir>\logs\rustpin-YYYY-MM-DD.log`；
//! - Release 构建：配合 `tracing/release_max_level_warn` 编译期裁剪 `INFO/DEBUG`，
//!   仅在发生 `WARN/ERROR` 时惰性追加写入 `<data_dir>\logs\rustpin-YYYY-MM-DD.log`（单日文件自动截断上限 256 KB），
//!   彻底移除 `tracing-subscriber` + `regex-automata` 带来的数百 KB 体积与初始化开销。

use std::fmt::{self, Write as _};
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Mutex;

use rustpin_platform::local_datetime_stamp;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

use crate::config::AppConfig;

const MAX_LOG_BYTES: u64 = 256 * 1024;
const LOGS_DIR_NAME: &str = "logs";

/// 根据本地时间戳（`YYYY-MM-DD_HH-MM-SS`）生成每日日志文件名：`rustpin-YYYY-MM-DD.log`。
fn daily_log_filename_from_stamp(stamp: &str) -> String {
    let date = stamp
        .split('_')
        .next()
        .filter(|s| s.len() == 10)
        .unwrap_or(stamp);
    format!("rustpin-{date}.log")
}

struct FieldCollector {
    message: String,
    fields: String,
}

impl FieldCollector {
    fn new() -> Self {
        Self {
            message: String::new(),
            fields: String::new(),
        }
    }
}

impl Visit for FieldCollector {
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message.push_str(value);
        } else {
            let _ = write!(self.fields, " {}={}", field.name(), value);
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.fields, " {}={value:?}", field.name());
        }
    }
}

struct LiteSubscriber {
    file_lock: Mutex<()>,
}

impl LiteSubscriber {
    fn append_error_log(&self, level: &Level, target: &str, collector: &FieldCollector) {
        let _guard = self.file_lock.lock();
        let dir = logs_dir();
        if fs::create_dir_all(&dir).is_err() {
            return;
        }
        // 只采集一次时间戳，避免跨午夜瞬间出现文件名与行内日期不一致。
        let stamp = local_datetime_stamp();
        let path = dir.join(daily_log_filename_from_stamp(&stamp));
        if let Ok(meta_file) = fs::metadata(&path) {
            if meta_file.len() > MAX_LOG_BYTES {
                let _ = fs::remove_file(&path);
            }
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(
                file,
                "[{stamp}] [{level}] {target}: {}{}",
                collector.message, collector.fields
            );
        }
    }
}

impl Subscriber for LiteSubscriber {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        #[cfg(debug_assertions)]
        {
            *metadata.level() <= Level::INFO
        }
        #[cfg(not(debug_assertions))]
        {
            *metadata.level() <= Level::WARN
        }
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let meta = event.metadata();
        if !self.enabled(meta) {
            return;
        }
        let mut collector = FieldCollector::new();
        event.record(&mut collector);
        let level = meta.level();
        let target = meta.target();

        #[cfg(debug_assertions)]
        {
            eprintln!(
                "[{level}] {target}: {}{}",
                collector.message, collector.fields
            );
        }

        if *level <= Level::WARN {
            self.append_error_log(level, target, &collector);
        }
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

/// 注册全局轻量级日志订阅器与 Panic 落盘钩子。
pub fn init_logging() {
    let subscriber = LiteSubscriber {
        file_lock: Mutex::new(()),
    };
    let _ = tracing::subscriber::set_global_default(subscriber);

    // Release 构建启用 `panic = "abort"`，安装全局 panic hook 确保闪退前将错误原因与位置写入日志文件。
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic payload".to_string()
        };
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "<unknown>".to_string());
        tracing::error!("未捕获 Panic ({location}): {payload}");
        prev_hook(info);
    }));
}

/// 获取当前数据目录下的日志文件夹路径（`<data_dir>\logs`）。
pub fn logs_dir() -> PathBuf {
    AppConfig::app_data_dir().join(LOGS_DIR_NAME)
}
