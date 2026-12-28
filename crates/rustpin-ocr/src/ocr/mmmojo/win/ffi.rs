//! MMMojo DLL 动态加载、函数指针表与宿主路径探测。

use std::ffi::{c_char, c_int, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExW, LoadLibraryW, LOAD_WITH_ALTERED_SEARCH_PATH,
};

use super::LOADED_MOJO;

pub(super) const MM_METHOD_PUSH: c_int = 1;

pub(super) const CB_USER_DATA: c_int = 0;
pub(super) const CB_READ_PUSH: c_int = 1;
pub(super) const CB_READ_PULL: c_int = 2;
pub(super) const CB_READ_SHARED: c_int = 3;
pub(super) const CB_REMOTE_CONNECT: c_int = 4;
pub(super) const CB_REMOTE_DISCONNECT: c_int = 5;
pub(super) const CB_REMOTE_PROCESS_LAUNCHED: c_int = 6;
pub(super) const CB_REMOTE_PROCESS_LAUNCH_FAILED: c_int = 7;
pub(super) const CB_REMOTE_MOJO_ERROR: c_int = 8;

pub(super) const PARAM_HOST_PROCESS: c_int = 0;
pub(super) const PARAM_EXE_PATH: c_int = 2;

pub(super) const REQ_V3_OCR_PUSH: u32 = 1;
pub(super) const REQ_V4_HAND_SHAKE: u32 = 10001;
pub(super) const REQ_V4_OCR_REQ: u32 = 10010;
pub(super) const REQ_V4_OCR_RESP: u32 = 10011;

type FnInitializeMMMojo = unsafe extern "C" fn(c_int, *const *const c_char);
type FnCreateMMMojoEnvironment = unsafe extern "C" fn() -> *mut c_void;
type FnSetMMMojoEnvironmentCallbacks = unsafe extern "C" fn(*mut c_void, c_int, ...);
type FnSetMMMojoEnvironmentInitParams = unsafe extern "C" fn(*mut c_void, c_int, ...);
type FnAppendMMSubProcessSwitchNative =
    unsafe extern "C" fn(*mut c_void, *const c_char, *const u16);
type FnStartMMMojoEnvironment = unsafe extern "C" fn(*mut c_void);
type FnStopMMMojoEnvironment = unsafe extern "C" fn(*mut c_void);
type FnRemoveMMMojoEnvironment = unsafe extern "C" fn(*mut c_void);
type FnCreateMMMojoWriteInfo = unsafe extern "C" fn(c_int, c_int, u32) -> *mut c_void;
type FnGetMMMojoWriteInfoRequest = unsafe extern "C" fn(*mut c_void, u32) -> *mut c_void;
type FnSendMMMojoWriteInfo = unsafe extern "C" fn(*mut c_void, *mut c_void) -> bool;
type FnRemoveMMMojoWriteInfo = unsafe extern "C" fn(*mut c_void);
type FnGetMMMojoReadInfoRequest = unsafe extern "C" fn(*const c_void, *mut u32) -> *const c_void;
type FnRemoveMMMojoReadInfo = unsafe extern "C" fn(*const c_void);

#[derive(Clone, Copy)]
pub(super) struct MojoApi {
    pub(super) initialize: FnInitializeMMMojo,
    pub(super) create_env: FnCreateMMMojoEnvironment,
    pub(super) set_callbacks: FnSetMMMojoEnvironmentCallbacks,
    pub(super) set_init_params: FnSetMMMojoEnvironmentInitParams,
    pub(super) append_switch: FnAppendMMSubProcessSwitchNative,
    pub(super) start_env: FnStartMMMojoEnvironment,
    pub(super) stop_env: FnStopMMMojoEnvironment,
    pub(super) remove_env: FnRemoveMMMojoEnvironment,
    pub(super) create_write_info: FnCreateMMMojoWriteInfo,
    pub(super) get_write_request: FnGetMMMojoWriteInfoRequest,
    pub(super) send_write_info: FnSendMMMojoWriteInfo,
    pub(super) remove_write_info: FnRemoveMMMojoWriteInfo,
    pub(super) get_read_request: FnGetMMMojoReadInfoRequest,
    pub(super) remove_read_info: FnRemoveMMMojoReadInfo,
}

unsafe impl Send for MojoApi {}
unsafe impl Sync for MojoApi {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeOcrProtocol {
    V3Exe,
    V4Dll,
}

#[derive(Debug, Clone)]
pub struct NativeLaunchSpec {
    pub protocol: NativeOcrProtocol,
    pub mojo_dll: PathBuf,
    pub host_exe: PathBuf,
    pub runtime_dir: PathBuf,
    pub component_path: PathBuf,
    pub switches: Vec<(String, PathBuf)>,
}

/// 校验本地 OCR 组件与运行库目录是否满足内置直连条件，并解析启动参数。
pub fn resolve_native_launch(ocr_path: &Path, runtime_dir: &Path) -> Option<NativeLaunchSpec> {
    if !ocr_path.is_file() || !runtime_dir.is_dir() {
        return None;
    }

    let effective_runtime = resolve_effective_runtime_dir(runtime_dir)?;
    let mojo_dll = effective_runtime.join(platform_mojo_dll_name());
    if !mojo_dll.is_file() {
        return None;
    }

    let clean_ocr = clean_windows_path(ocr_path);
    let clean_runtime = clean_windows_path(&effective_runtime);
    let ext = clean_ocr
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())?;

    if ext == "dll" {
        let app_dir = clean_ocr.parent()?.to_path_buf();
        let app_name = clean_ocr.file_stem()?.to_str()?.to_string();
        let host_exe = find_v4_host_exe(&clean_runtime)?;
        let switches = vec![
            ("no-sandbox".to_string(), PathBuf::new()),
            ("user-lib-dir".to_string(), clean_runtime.clone()),
            ("type".to_string(), PathBuf::from(app_name)),
            ("app-path".to_string(), app_dir),
        ];
        Some(NativeLaunchSpec {
            protocol: NativeOcrProtocol::V4Dll,
            mojo_dll,
            host_exe,
            runtime_dir: clean_runtime,
            component_path: clean_ocr,
            switches,
        })
    } else if ext == "exe" {
        // 微信 3.9.x 的 WeChatOCR.exe 仅需传递 user-lib-dir，无需 Chromium 4.x 的空值 no-sandbox 开关。
        let switches = vec![("user-lib-dir".to_string(), clean_runtime.clone())];
        Some(NativeLaunchSpec {
            protocol: NativeOcrProtocol::V3Exe,
            mojo_dll,
            host_exe: clean_ocr.clone(),
            runtime_dir: clean_runtime,
            component_path: clean_ocr,
            switches,
        })
    } else {
        None
    }
}

pub(crate) const fn platform_mojo_dll_name() -> &'static str {
    if cfg!(target_pointer_width = "64") {
        "mmmojo_64.dll"
    } else {
        "mmmojo.dll"
    }
}

/// 若用户选择了微信安装根目录（如 `...\Tencent\WeChat`），自动向下探测一级版本目录（如 `[3.9.2.23]`）。
pub(crate) fn resolve_effective_runtime_dir(dir: &Path) -> Option<PathBuf> {
    let mojo_name = platform_mojo_dll_name();
    if dir.join(mojo_name).is_file() {
        return Some(dir.to_path_buf());
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join(mojo_name).is_file())
        .collect();
    subdirs.sort_by(|a, b| crate::ocr::local::natural_path_cmp(a, b));
    subdirs.pop()
}

/// 仅匹配微信 4.x 的宿主页程序，禁止将 3.x 的 `WeChat.exe` 误配给 `wxocr.dll` 导致子进程秒退断开。
pub(crate) fn find_v4_host_exe(runtime_dir: &Path) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(parent) = runtime_dir.parent() {
        candidates.push(parent.join("Weixin.exe"));
        candidates.push(parent.join("weixin.exe"));
    }
    candidates.push(runtime_dir.join("Weixin.exe"));
    candidates.push(runtime_dir.join("WeixinExt.exe"));
    candidates.into_iter().find(|p| p.is_file())
}

pub(super) fn clean_windows_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let trimmed = if stripped.len() > 3 {
        stripped.trim_end_matches(['\\', '/'])
    } else {
        stripped
    };
    PathBuf::from(trimmed)
}

pub(super) fn load_mojo_api(mojo_dll: &Path) -> Result<MojoApi, String> {
    let lock = LOADED_MOJO.get_or_init(|| Mutex::new(None));
    let mut guard = lock
        .lock()
        .map_err(|_| "本地 OCR 运行库锁异常".to_string())?;
    if let Some((_, api)) = guard.as_ref() {
        return Ok(*api);
    }

    unsafe {
        let file_name = mojo_dll
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(platform_mojo_dll_name());
        let name_wide = to_wide_null(file_name);
        let full_wide = to_wide_null(&mojo_dll.to_string_lossy());

        let module: HMODULE = match GetModuleHandleW(PCWSTR(name_wide.as_ptr())) {
            Ok(m) if !m.is_invalid() => m,
            // 使用 LOAD_WITH_ALTERED_SEARCH_PATH 优先从微信运行库同目录解析依赖 DLL（如 3.9.x 配套库）。
            _ => LoadLibraryExW(
                PCWSTR(full_wide.as_ptr()),
                None,
                LOAD_WITH_ALTERED_SEARCH_PATH,
            )
            .or_else(|_| LoadLibraryW(PCWSTR(full_wide.as_ptr())))
            .map_err(|e| format!("加载 {} 失败：{e}", mojo_dll.display()))?,
        };

        let api = resolve_api(module)?;
        (api.initialize)(0, std::ptr::null());
        *guard = Some((mojo_dll.to_path_buf(), api));
        Ok(api)
    }
}

unsafe fn resolve_api(module: HMODULE) -> Result<MojoApi, String> {
    macro_rules! load_sym {
        ($name:literal, $ty:ty) => {{
            let cname = CString::new($name).map_err(|e| e.to_string())?;
            let proc = GetProcAddress(module, PCSTR(cname.as_ptr() as *const u8))
                .ok_or_else(|| format!("mmmojo 缺少导出符号：{}", $name))?;
            std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(proc)
        }};
    }

    Ok(MojoApi {
        initialize: load_sym!("InitializeMMMojo", FnInitializeMMMojo),
        create_env: load_sym!("CreateMMMojoEnvironment", FnCreateMMMojoEnvironment),
        set_callbacks: load_sym!(
            "SetMMMojoEnvironmentCallbacks",
            FnSetMMMojoEnvironmentCallbacks
        ),
        set_init_params: load_sym!(
            "SetMMMojoEnvironmentInitParams",
            FnSetMMMojoEnvironmentInitParams
        ),
        append_switch: load_sym!(
            "AppendMMSubProcessSwitchNative",
            FnAppendMMSubProcessSwitchNative
        ),
        start_env: load_sym!("StartMMMojoEnvironment", FnStartMMMojoEnvironment),
        stop_env: load_sym!("StopMMMojoEnvironment", FnStopMMMojoEnvironment),
        remove_env: load_sym!("RemoveMMMojoEnvironment", FnRemoveMMMojoEnvironment),
        create_write_info: load_sym!("CreateMMMojoWriteInfo", FnCreateMMMojoWriteInfo),
        get_write_request: load_sym!("GetMMMojoWriteInfoRequest", FnGetMMMojoWriteInfoRequest),
        send_write_info: load_sym!("SendMMMojoWriteInfo", FnSendMMMojoWriteInfo),
        remove_write_info: load_sym!("RemoveMMMojoWriteInfo", FnRemoveMMMojoWriteInfo),
        get_read_request: load_sym!("GetMMMojoReadInfoRequest", FnGetMMMojoReadInfoRequest),
        remove_read_info: load_sym!("RemoveMMMojoReadInfo", FnRemoveMMMojoReadInfo),
    })
}

pub(super) fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(super) fn canonical_windows_path(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string()
}

// ---------- 极简 Protobuf Wire 编解码（零第三方依赖） ----------
