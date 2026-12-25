//! Windows 双轨开机自启与提权管理（启动文件夹 `.lnk` + 任务计划程序 XML）。
//!
//! - **普通轨（默认，含内置 Administrator 账户）**：通过 Win32 COM (`IShellLinkW` + `IPersistFile`)
//!   在 `FOLDERID_Startup` 创建 `RustPin.lnk`，彻底不写注册表、不拉起命令行子进程，且原生显示于
//!   任务管理器「启动应用」。
//! - **管理员轨（免 UAC 自启）**：通过 Win32 COM (`ITaskService`) 直接注册 UTF-16 任务 XML，
//!   绑定当前用户 SID、`HighestAvailable`、`DisallowStartIfOnBatteries=false` 与
//!   `ExecutionTimeLimit=PT0S`，既避免 `/TR` 路径转义问题，也避免笔记本电池不触发与 72 小时被杀。
//! - 每次切换均会静默清理旧版遗留的 `HKCU\...\Run\RustPin` 注册表项，确保无双启残留。

use std::ffi::c_void;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use windows::core::{w, Interface, BSTR, HRESULT, HSTRING, PCWSTR, PWSTR, VARIANT};
use windows::Win32::Foundation::{
    CloseHandle, LocalFree, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, HANDLE,
    HLOCAL, RPC_E_CHANGED_MODE, S_FALSE, S_OK,
};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetSidIdentifierAuthority, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    IsValidSid, TokenElevation, TokenUser, PSID, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER,
    KEY_SET_VALUE, RRF_RT_REG_SZ,
};
use windows::Win32::System::TaskScheduler::{
    ITaskService, TaskScheduler, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::Win32::UI::Shell::{
    FOLDERID_Startup, IShellLinkW, SHGetKnownFolderPath, ShellExecuteExW, ShellLink,
    KF_FLAG_DEFAULT, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::traits::AutoStartMode;

const SHORTCUT_FILENAME: &str = "RustPin.lnk";
const TASK_NAME: &str = "RustPin";
const AUTO_START_ARG: &str = "--auto-start";
const RUN_REG_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE_NAME: PCWSTR = w!("RustPin");
const SECURITY_NT_AUTHORITY: [u8; 6] = [0, 0, 0, 0, 0, 5];
const SECURITY_NT_NON_UNIQUE: u32 = 21;
const DOMAIN_USER_RID_ADMIN: u32 = 500;

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct OwnedHKey(HKEY);

impl Drop for OwnedHKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

struct CoTaskMemPwstr(PWSTR);

impl Drop for CoTaskMemPwstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0 .0.cast::<c_void>()));
            }
        }
    }
}

struct LocalAllocPwstr(PWSTR);

impl Drop for LocalAllocPwstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = LocalFree(HLOCAL(self.0 .0.cast::<c_void>()));
            }
        }
    }
}

/// 线程 COM 套间守卫：仅当本次初始化返回 `S_OK`/`S_FALSE` 时在离开作用域配对 `CoUninitialize`。
struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> io::Result<Self> {
        let hr: HRESULT = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            // 当前线程已由外层框架（如 winit/Slint）按 MTA 初始化，直接复用而不反初始化。
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(io::Error::from(windows::core::Error::from(hr)))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// 查询当前进程是否以管理员（提权）身份运行。
pub fn is_process_elevated() -> bool {
    let mut raw_token = HANDLE::default();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) }.is_err() {
        return false;
    }
    let token = OwnedHandle(raw_token);
    let mut elevation = TOKEN_ELEVATION::default();
    let mut ret_len = 0u32;
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
    }
    .is_ok();
    ok && elevation.TokenIsElevated != 0
}

/// 查询当前登录账户是否为 Windows 内置 Administrator（`S-1-5-21-...-500`）。
///
/// 内置 Administrator 默认不受 UAC 过滤，进程天然具备管理员权限，自启走普通 `.lnk` 即可。
pub fn is_builtin_admin_account() -> bool {
    with_current_user_sid(|sid| unsafe {
        if !IsValidSid(sid).as_bool() {
            return false;
        }
        let authority = GetSidIdentifierAuthority(sid);
        if authority.is_null() || (*authority).Value != SECURITY_NT_AUTHORITY {
            return false;
        }
        let count_ptr = GetSidSubAuthorityCount(sid);
        if count_ptr.is_null() {
            return false;
        }
        let count = u32::from(*count_ptr);
        if count < 2 {
            return false;
        }
        let first = *GetSidSubAuthority(sid, 0);
        let last = *GetSidSubAuthority(sid, count - 1);
        first == SECURITY_NT_NON_UNIQUE && last == DOMAIN_USER_RID_ADMIN
    })
    .unwrap_or(false)
}

/// 使用 `ShellExecuteExW("runas")` 以管理员权限重新拉起当前可执行文件。
///
/// 返回 `Ok(true)` 表示已成功发起提权实例，`Ok(false)` 表示用户在 UAC 弹窗中取消。
pub fn spawn_elevated(args: &str) -> io::Result<bool> {
    let exe = std::env::current_exe()?;
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(args);
    let dir = exe.parent().map(|p| HSTRING::from(p.as_os_str()));

    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: if args.is_empty() {
            PCWSTR::null()
        } else {
            PCWSTR(params.as_ptr())
        },
        lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) => Ok(true),
        Err(err) if err.code() == ERROR_CANCELLED.to_hresult() => Ok(false),
        Err(err) => Err(io::Error::from(err)),
    }
}

/// 按双轨策略同步当前用户开机自启状态，并自动清理旧版注册表与异轨残留。
pub fn set_auto_start(mode: AutoStartMode) -> io::Result<()> {
    let effective = resolve_effective_mode(mode, is_builtin_admin_account());
    match effective {
        AutoStartMode::Disabled => {
            remove_startup_shortcut()?;
            remove_legacy_run_reg();
            remove_scheduled_task()?;
            Ok(())
        }
        AutoStartMode::Standard => {
            let exe = std::env::current_exe()?;
            // 先移除可能存在的计划任务（若存在高权限任务但当前无权删除则立即报错，防止双开）。
            remove_scheduled_task()?;
            create_startup_shortcut(&exe)?;
            remove_legacy_run_reg();
            Ok(())
        }
        AutoStartMode::Elevated => {
            let exe = std::env::current_exe()?;
            // 先注册计划任务，成功后再清理 `.lnk` 与旧注册表，避免提权失败导致原自启丢失。
            register_elevated_task(&exe)?;
            remove_startup_shortcut()?;
            remove_legacy_run_reg();
            Ok(())
        }
    }
}

/// 判断系统侧自启状态是否需要与配置重新同步（用于启动期低开销路径接管与旧版迁移）。
pub fn auto_start_needs_sync(expected_mode: AutoStartMode, recorded_exe: &str) -> bool {
    let effective = resolve_effective_mode(expected_mode, is_builtin_admin_account());
    if effective == AutoStartMode::Disabled {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe_str = exe.to_string_lossy();
    let exe_matches = !recorded_exe.is_empty() && recorded_exe.eq_ignore_ascii_case(&exe_str);
    let has_legacy_reg = legacy_run_reg_exists();
    let has_lnk = startup_shortcut_path().is_ok_and(|p| p.is_file());

    match effective {
        AutoStartMode::Disabled => false,
        AutoStartMode::Standard => !exe_matches || !has_lnk || has_legacy_reg,
        AutoStartMode::Elevated => !exe_matches || has_lnk || has_legacy_reg,
    }
}

const fn resolve_effective_mode(mode: AutoStartMode, is_builtin_admin: bool) -> AutoStartMode {
    match mode {
        AutoStartMode::Elevated if is_builtin_admin => AutoStartMode::Standard,
        other => other,
    }
}

fn with_current_user_sid<R>(f: impl FnOnce(PSID) -> R) -> io::Result<R> {
    let mut raw_token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) }
        .map_err(io::Error::from)?;
    let token = OwnedHandle(raw_token);

    let mut size = 0u32;
    let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &mut size) };
    if size == 0 {
        return Err(io::Error::other("failed to query TokenUser size"));
    }
    let mut buf = vec![0u8; size as usize];
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            size,
            &mut size,
        )
    }
    .map_err(io::Error::from)?;

    let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    Ok(f(user.User.Sid))
}

fn current_user_sid_string() -> io::Result<String> {
    with_current_user_sid(|sid| {
        let mut raw_ptr = PWSTR::null();
        unsafe { ConvertSidToStringSidW(sid, &mut raw_ptr) }.map_err(io::Error::from)?;
        let _guard = LocalAllocPwstr(raw_ptr);
        unsafe { raw_ptr.to_string() }
            .map_err(|e| io::Error::other(format!("invalid UTF-16 SID: {e}")))
    })?
}

fn startup_shortcut_path() -> io::Result<PathBuf> {
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DEFAULT, None) }
        .map_err(io::Error::from)?;
    let _guard = CoTaskMemPwstr(raw);
    let dir = unsafe { raw.to_string() }
        .map_err(|e| io::Error::other(format!("invalid Startup folder path: {e}")))?;
    Ok(PathBuf::from(dir).join(SHORTCUT_FILENAME))
}

fn create_startup_shortcut(exe_path: &Path) -> io::Result<()> {
    let _com = ComGuard::init()?;
    let lnk_path = startup_shortcut_path()?;
    if let Some(parent) = lnk_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(io::Error::from)?;
    let exe_h = HSTRING::from(exe_path.as_os_str());
    let arg_h = HSTRING::from(AUTO_START_ARG);
    let lnk_h = HSTRING::from(lnk_path.as_os_str());

    unsafe {
        link.SetPath(&exe_h).map_err(io::Error::from)?;
        link.SetArguments(&arg_h).map_err(io::Error::from)?;
        if let Some(parent) = exe_path.parent() {
            let dir_h = HSTRING::from(parent.as_os_str());
            link.SetWorkingDirectory(&dir_h).map_err(io::Error::from)?;
        }
        link.SetDescription(w!("RustPin 开机自启"))
            .map_err(io::Error::from)?;
        link.SetIconLocation(&exe_h, 0).map_err(io::Error::from)?;

        let persist: IPersistFile = link.cast().map_err(io::Error::from)?;
        persist.Save(&lnk_h, true).map_err(io::Error::from)?;
    }
    Ok(())
}

fn remove_startup_shortcut() -> io::Result<()> {
    let lnk_path = startup_shortcut_path()?;
    match fs::remove_file(&lnk_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn legacy_run_reg_exists() -> bool {
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_REG_SUBKEY,
            RUN_VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    };
    status.is_ok()
}

/// 原生 Win32 静默清理旧版本遗留的 `HKCU\...\Run\RustPin` 键值（不拉起 `reg.exe`）。
fn remove_legacy_run_reg() {
    let mut raw_key = HKEY::default();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_REG_SUBKEY,
            0,
            KEY_SET_VALUE,
            &mut raw_key,
        )
    };
    if status.is_ok() {
        let key = OwnedHKey(raw_key);
        let _ = unsafe { RegDeleteValueW(key.0, RUN_VALUE_NAME) };
    }
}

fn connect_root_task_folder(
) -> io::Result<(ComGuard, windows::Win32::System::TaskScheduler::ITaskFolder)> {
    let com = ComGuard::init()?;
    let service: ITaskService =
        unsafe { CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER) }
            .map_err(io::Error::from)?;
    let empty = VARIANT::default();
    unsafe { service.Connect(&empty, &empty, &empty, &empty) }.map_err(io::Error::from)?;
    let folder = unsafe { service.GetFolder(&BSTR::from("\\")) }.map_err(io::Error::from)?;
    Ok((com, folder))
}

fn remove_scheduled_task() -> io::Result<()> {
    let (_com, folder) = connect_root_task_folder()?;
    match unsafe { folder.DeleteTask(&BSTR::from(TASK_NAME), 0) } {
        Ok(()) => Ok(()),
        Err(err)
            if err.code() == ERROR_FILE_NOT_FOUND.to_hresult()
                || err.code() == ERROR_PATH_NOT_FOUND.to_hresult() =>
        {
            Ok(())
        }
        Err(err) => Err(io::Error::from(err)),
    }
}

fn register_elevated_task(exe_path: &Path) -> io::Result<()> {
    if !is_process_elevated() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "注册管理员免 UAC 自启任务需要管理员权限",
        ));
    }
    let sid = current_user_sid_string()?;
    let xml = build_logon_task_xml(&exe_path.to_string_lossy(), &sid);
    let (_com, folder) = connect_root_task_folder()?;
    let empty = VARIANT::default();
    unsafe {
        folder.RegisterTask(
            &BSTR::from(TASK_NAME),
            &BSTR::from(xml),
            TASK_CREATE_OR_UPDATE.0,
            &empty,
            &empty,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &empty,
        )
    }
    .map_err(io::Error::from)?;
    Ok(())
}

/// 生成供 Task Scheduler COM 接口直接消费的登录触发任务 XML。
///
/// 关键配置说明：
/// - `DisallowStartIfOnBatteries = false` / `StopIfGoingOnBatteries = false`：确保笔记本电池开机正常触发；
/// - `ExecutionTimeLimit = PT0S`：关闭默认的 72 小时超时强杀，保证托盘常驻不被中断；
/// - `LogonTrigger` 与 `Principal` 均绑定当前用户 SID，并设置 `HighestAvailable` 实现免 UAC 提权。
pub(crate) fn build_logon_task_xml(exe_path: &str, user_sid: &str) -> String {
    let escaped_sid = xml_escape(user_sid);
    let escaped_exe = xml_escape(exe_path);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>RustPin 开机自启</Description>
    <URI>\{TASK_NAME}</URI>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{escaped_sid}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{escaped_sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{escaped_exe}</Command>
      <Arguments>{AUTO_START_ARG}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml_escapes_special_chars_and_sets_safe_flags() {
        let xml = build_logon_task_xml(
            r#"C:\Program Files\Rust & Pin's "App"\rustpin.exe"#,
            "S-1-5-21-100-200-300-1001",
        );
        assert!(xml.contains(
            r"<Command>C:\Program Files\Rust &amp; Pin&apos;s &quot;App&quot;\rustpin.exe</Command>"
        ));
        assert!(xml.contains("<Arguments>--auto-start</Arguments>"));
        assert!(xml.contains("<UserId>S-1-5-21-100-200-300-1001</UserId>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
        assert!(xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
    }

    #[test]
    fn builtin_admin_downgrades_elevated_mode_to_standard() {
        assert_eq!(
            resolve_effective_mode(AutoStartMode::Elevated, true),
            AutoStartMode::Standard
        );
        assert_eq!(
            resolve_effective_mode(AutoStartMode::Elevated, false),
            AutoStartMode::Elevated
        );
        assert_eq!(
            resolve_effective_mode(AutoStartMode::Standard, true),
            AutoStartMode::Standard
        );
        assert_eq!(
            resolve_effective_mode(AutoStartMode::Disabled, true),
            AutoStartMode::Disabled
        );
    }
}
