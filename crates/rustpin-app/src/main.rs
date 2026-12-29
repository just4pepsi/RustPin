#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod canvas;
mod config;
mod feedback;
mod history;
mod icons;
mod image_editor;
mod ocr_layout;
mod overlay;
mod pin;
mod record_ui;
mod render;
mod runtime;
mod session;
mod settings_ui;
mod stitch_ui;
mod text;
mod theme;
mod translate_ui;
mod updater;
mod widgets;

use app::{bus as controller_bus, events as app_events};
use feedback::{countdown, floating_ui, record_result, toast};
use history::{translate as translate_history, ui as history_ui};
use runtime::{logging, memory, sha256};
use text::engine as text_engine;
use theme::app_icon;
use updater::schedule as update_schedule;
use widgets::{color_picker, size_editor};

use std::time::Duration;

use rustpin_platform::{
    enable_per_monitor_v2, is_builtin_admin_account, is_process_elevated, spawn_elevated,
    PlatformError, SingleInstance,
};
use tracing::{error, info, warn};

use crate::config::AppConfig;

/// 进程启动命令行选项（区分系统自启、管理员提权交接与手动启动）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LaunchArgs {
    /// 由系统开机自启（启动文件夹 `.lnk` 或计划任务）拉起。
    pub(crate) auto_start: bool,
    /// 由旧实例移交启动（如 UAC 提权重启），等待旧实例释放单实例锁。
    pub(crate) relaunch: bool,
    /// 启动就绪后自动打开设置中心（用于提权重启后无缝回到系统设置页）。
    pub(crate) open_settings: bool,
    /// 提权重启接管后将 `run_as_admin` 落盘并切换至管理员自启轨。
    pub(crate) apply_admin: bool,
    /// 禁止再次触发自动提权，防止异常环境下的循环重启。
    pub(crate) no_elevate: bool,
}

impl LaunchArgs {
    fn parse<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut out = Self::default();
        for raw in args {
            match raw.as_ref() {
                "--auto-start" => out.auto_start = true,
                "--relaunch" => out.relaunch = true,
                "--open-settings" => out.open_settings = true,
                "--apply-admin" => out.apply_admin = true,
                "--no-elevate" => out.no_elevate = true,
                _ => {}
            }
        }
        out
    }

    fn build_elevation_handoff_args(&self) -> String {
        let mut parts = vec!["--relaunch", "--no-elevate"];
        if self.auto_start {
            parts.push("--auto-start");
        }
        if self.open_settings {
            parts.push("--open-settings");
        }
        parts.join(" ")
    }
}

fn acquire_single_instance(wait_for_handoff: bool) -> Result<SingleInstance, PlatformError> {
    if !wait_for_handoff {
        return SingleInstance::acquire();
    }
    for _ in 0..75 {
        match SingleInstance::acquire() {
            Ok(lock) => return Ok(lock),
            Err(PlatformError::AlreadyRunning) => {
                std::thread::sleep(Duration::from_millis(80));
            }
            Err(err) => return Err(err),
        }
    }
    SingleInstance::acquire()
}

fn main() {
    logging::init_logging();
    enable_per_monitor_v2();

    let launch_args = LaunchArgs::parse(std::env::args().skip(1));

    let _instance = match acquire_single_instance(launch_args.relaunch) {
        Ok(lock) => lock,
        Err(PlatformError::AlreadyRunning) => {
            warn!("RustPin is already running");
            return;
        }
        Err(err) => {
            error!("single-instance lock failed: {err}");
            return;
        }
    };

    updater::cleanup_stale_update_files();

    let mut config = AppConfig::load();
    if config.run_as_admin
        && !launch_args.no_elevate
        && !is_builtin_admin_account()
        && !is_process_elevated()
    {
        let handoff = launch_args.build_elevation_handoff_args();
        match spawn_elevated(&handoff) {
            Ok(true) => {
                info!("relaunched RustPin with administrator privileges");
                // 返回后立即释放 `_instance`，由带 `--relaunch` 的高权限实例接管。
                return;
            }
            Ok(false) => {
                warn!("user cancelled UAC prompt on startup; continuing with standard privileges");
            }
            Err(err) => {
                warn!("failed to elevate on startup ({err}); continuing with standard privileges");
            }
        }
    }

    if launch_args.apply_admin && is_process_elevated() {
        config.run_as_admin = true;
        if config.auto_start {
            match config::apply_auto_start(true, true) {
                Ok(exe_path) => config.auto_start_exe = exe_path,
                Err(err) => warn!("failed to register elevated auto-start after relaunch: {err}"),
            }
        }
        if let Err(err) = config.save() {
            warn!("failed to save run_as_admin config after relaunch: {err}");
        }
    }

    config::sync_auto_start_on_launch(&mut config);

    if let Err(err) = app::run_app(config, launch_args) {
        error!("fatal error: {err}");
    }
}

#[cfg(test)]
mod launch_args_tests {
    use super::LaunchArgs;

    #[test]
    fn parses_launch_flags_and_ignores_unknown_tokens() {
        let args = LaunchArgs::parse([
            "--auto-start",
            "--relaunch",
            "--open-settings",
            "--apply-admin",
            "--no-elevate",
            "--unknown",
        ]);
        assert_eq!(
            args,
            LaunchArgs {
                auto_start: true,
                relaunch: true,
                open_settings: true,
                apply_admin: true,
                no_elevate: true,
            }
        );
    }

    #[test]
    fn elevation_handoff_preserves_auto_start_and_settings_flags() {
        let args = LaunchArgs::parse(["--auto-start", "--open-settings"]);
        assert_eq!(
            args.build_elevation_handoff_args(),
            "--relaunch --no-elevate --auto-start --open-settings"
        );
        assert_eq!(
            LaunchArgs::default().build_elevation_handoff_args(),
            "--relaunch --no-elevate"
        );
    }
}
