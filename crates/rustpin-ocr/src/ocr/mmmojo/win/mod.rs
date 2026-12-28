//! Windows 本地 MMMojo OCR 宿主进程管理与会话调度。

mod ffi;
mod proto;

use std::collections::HashMap;
use std::ffi::{c_int, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rustpin_core::PhysicalRect;

use crate::{OcrError, OcrResult};
use ffi::*;
pub(crate) use ffi::{find_v4_host_exe, platform_mojo_dll_name};
pub use ffi::{resolve_native_launch, NativeLaunchSpec, NativeOcrProtocol};
use proto::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionPhase {
    Pending,
    Ready,
    Failed,
}

struct SessionShared {
    protocol: NativeOcrProtocol,
    api: MojoApi,
    state: Mutex<SessionState>,
    cv: Condvar,
}

const V3_POST_CONNECT_INIT_GRACE: Duration = Duration::from_millis(300);

struct SessionState {
    phase: SessionPhase,
    connected: bool,
    connected_at: Option<Instant>,
    last_error: Option<String>,
    pending_dims: HashMap<u64, (u32, u32)>,
    completed: HashMap<u64, Result<OcrResult, String>>,
}

struct MojoOcrSession {
    key: (PathBuf, PathBuf),
    protocol: NativeOcrProtocol,
    api: MojoApi,
    env: *mut c_void,
    shared: Arc<SessionShared>,
    raw_user_data: *mut c_void,
    /// 保持传入 `SetMMMojoEnvironmentInitParams` / `AppendMMSubProcessSwitchNative` 的缓冲存活至会话结束，
    /// 避免部分版本 `mmmojo_64.dll` 异步拉起子进程时读取到已释放的悬空指针。
    _exe_wide: Vec<u16>,
    _switch_bufs: Vec<(CString, Vec<u16>)>,
    last_used: Instant,
}

// 仅在全局互斥锁保护下访问环境句柄
unsafe impl Send for MojoOcrSession {}

impl Drop for MojoOcrSession {
    fn drop(&mut self) {
        unsafe {
            if !self.env.is_null() {
                (self.api.stop_env)(self.env);
                (self.api.remove_env)(self.env);
                self.env = std::ptr::null_mut();
            }
            if !self.raw_user_data.is_null() {
                let _ = Arc::from_raw(self.raw_user_data as *const SessionShared);
                self.raw_user_data = std::ptr::null_mut();
            }
        }
    }
}

static LOADED_MOJO: OnceLock<Mutex<Option<(PathBuf, MojoApi)>>> = OnceLock::new();
static GLOBAL_SESSION: OnceLock<Mutex<Option<MojoOcrSession>>> = OnceLock::new();
static NEXT_TASK_ID: AtomicU64 = AtomicU64::new(2);

/// 通过内置 MMMojo IPC 直接调用本地 OCR 组件识别指定图片路径。
pub fn recognize_image_native(
    spec: &NativeLaunchSpec,
    image_path: &Path,
    img_width: u32,
    img_height: u32,
) -> Result<OcrResult, OcrError> {
    let api = load_mojo_api(&spec.mojo_dll).map_err(OcrError::Failed)?;
    let session_lock = GLOBAL_SESSION.get_or_init(|| Mutex::new(None));
    let mut guard = session_lock
        .lock()
        .map_err(|_| OcrError::Failed("本地 OCR 会话锁异常".into()))?;

    let key = (spec.component_path.clone(), spec.runtime_dir.clone());
    let abs_path = canonical_windows_path(image_path);

    for attempt in 0..2 {
        let reused = match guard.as_ref() {
            Some(session) if session.key == key => {
                let st = session.shared.state.lock().ok();
                !matches!(st.map(|s| s.phase), Some(SessionPhase::Failed) | None)
            }
            _ => false,
        };

        if !reused {
            *guard = None;
            let session = start_session(api, spec, key.clone())?;
            *guard = Some(session);
        }

        let session = guard
            .as_mut()
            .ok_or_else(|| OcrError::Failed("本地 OCR 会话初始化失败".into()))?;
        session.last_used = Instant::now();

        if let Err(err) = wait_ready(&session.shared, Duration::from_secs(6)) {
            *guard = None;
            if reused && attempt == 0 {
                continue;
            }
            return Err(err);
        }

        let task_id = NEXT_TASK_ID.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut st) = session.shared.state.lock() {
            st.pending_dims.insert(task_id, (img_width, img_height));
        }

        let (request_id, payload) = match session.protocol {
            NativeOcrProtocol::V4Dll => (REQ_V4_OCR_REQ, encode_v4_request(task_id, &abs_path)),
            NativeOcrProtocol::V3Exe => (REQ_V3_OCR_PUSH, encode_v3_request(task_id, &abs_path)),
        };

        if !send_pb(session.api, session.env, request_id, &payload) {
            if let Ok(mut st) = session.shared.state.lock() {
                st.pending_dims.remove(&task_id);
            }
            *guard = None;
            if reused && attempt == 0 {
                continue;
            }
            return Err(OcrError::Failed("发送本地 OCR 识别请求失败".into()));
        }

        match wait_task_result(&session.shared, task_id, Duration::from_secs(12)) {
            Ok(mut ocr) => {
                if let Some(s) = guard.as_mut() {
                    s.last_used = Instant::now();
                }
                normalize_bounds(&mut ocr, img_width, img_height);
                return Ok(ocr);
            }
            Err(err) => {
                if let Ok(mut st) = session.shared.state.lock() {
                    st.pending_dims.remove(&task_id);
                }
                let disconnected = err.contains("超时") || err.contains("断开");
                if disconnected {
                    *guard = None;
                }
                if reused && disconnected && attempt == 0 {
                    continue;
                }
                return Err(OcrError::Failed(err));
            }
        }
    }

    Err(OcrError::Failed("本地 OCR 重试后仍未成功".into()))
}

/// 若本地 OCR 长驻子进程已闲置超过 `max_idle`，主动断开并释放后台内存；返回是否执行了释放。
pub fn shutdown_idle_session(max_idle: Duration) -> bool {
    let Some(session_lock) = GLOBAL_SESSION.get() else {
        return false;
    };
    let Ok(mut guard) = session_lock.try_lock() else {
        return false;
    };
    let expired = guard
        .as_ref()
        .is_some_and(|s| s.last_used.elapsed() >= max_idle);
    if expired {
        *guard = None;
        true
    } else {
        false
    }
}

fn start_session(
    api: MojoApi,
    spec: &NativeLaunchSpec,
    key: (PathBuf, PathBuf),
) -> Result<MojoOcrSession, OcrError> {
    let env = unsafe { (api.create_env)() };
    if env.is_null() {
        return Err(OcrError::Failed(
            "CreateMMMojoEnvironment 返回空指针".into(),
        ));
    }

    let shared = Arc::new(SessionShared {
        protocol: spec.protocol,
        api,
        state: Mutex::new(SessionState {
            phase: SessionPhase::Pending,
            connected: false,
            connected_at: None,
            last_error: None,
            pending_dims: HashMap::new(),
            completed: HashMap::new(),
        }),
        cv: Condvar::new(),
    });
    let raw_user_data = Arc::into_raw(shared.clone()) as *mut c_void;

    let exe_wide = to_wide_null(&spec.host_exe.to_string_lossy());
    let mut switch_bufs: Vec<(CString, Vec<u16>)> = Vec::with_capacity(spec.switches.len());
    for (k, v) in &spec.switches {
        if let Ok(ck) = CString::new(k.as_str()) {
            let vw = to_wide_null(&v.to_string_lossy());
            switch_bufs.push((ck, vw));
        }
    }

    unsafe {
        (api.set_callbacks)(env, CB_USER_DATA, raw_user_data);
        (api.set_callbacks)(env, CB_READ_PUSH, cb_read_push as *const c_void);
        (api.set_callbacks)(env, CB_READ_PULL, cb_read_noop as *const c_void);
        (api.set_callbacks)(env, CB_READ_SHARED, cb_read_noop as *const c_void);
        (api.set_callbacks)(env, CB_REMOTE_CONNECT, cb_remote_connect as *const c_void);
        (api.set_callbacks)(
            env,
            CB_REMOTE_DISCONNECT,
            cb_remote_disconnect as *const c_void,
        );
        (api.set_callbacks)(
            env,
            CB_REMOTE_PROCESS_LAUNCHED,
            cb_process_launched as *const c_void,
        );
        (api.set_callbacks)(
            env,
            CB_REMOTE_PROCESS_LAUNCH_FAILED,
            cb_launch_failed as *const c_void,
        );
        (api.set_callbacks)(env, CB_REMOTE_MOJO_ERROR, cb_mojo_error as *const c_void);

        (api.set_init_params)(env, PARAM_HOST_PROCESS, 1_i32);
        (api.set_init_params)(env, PARAM_EXE_PATH, exe_wide.as_ptr());

        for (ck, vw) in &switch_bufs {
            (api.append_switch)(env, ck.as_ptr(), vw.as_ptr());
        }

        (api.start_env)(env);
    }

    Ok(MojoOcrSession {
        key,
        protocol: spec.protocol,
        api,
        env,
        shared,
        raw_user_data,
        _exe_wide: exe_wide,
        _switch_bufs: switch_bufs,
        last_used: Instant::now(),
    })
}

fn wait_ready(shared: &SessionShared, timeout: Duration) -> Result<(), OcrError> {
    let deadline = Instant::now() + timeout;
    let mut guard = shared
        .state
        .lock()
        .map_err(|_| OcrError::Failed("状态锁异常".into()))?;

    while guard.phase == SessionPhase::Pending {
        let now = Instant::now();
        // 微信 3.9 部分旧版 WeChatOCR.exe 建立 IPC 后不主动推送 Init 握手包：
        // 若 RemoteConnect(true) 已成功且短暂宽限期内未收到 Init 错误，即视为就绪可直接派发任务。
        if shared.protocol == NativeOcrProtocol::V3Exe && guard.connected {
            if let Some(conn_at) = guard.connected_at {
                if now.saturating_duration_since(conn_at) >= V3_POST_CONNECT_INIT_GRACE {
                    guard.phase = SessionPhase::Ready;
                    break;
                }
            }
        }
        if now >= deadline {
            return Err(OcrError::Failed("等待本地 OCR 子进程握手超时".into()));
        }
        let mut wait_dur = deadline - now;
        if shared.protocol == NativeOcrProtocol::V3Exe && guard.connected {
            if let Some(conn_at) = guard.connected_at {
                let grace_left = V3_POST_CONNECT_INIT_GRACE
                    .saturating_sub(now.saturating_duration_since(conn_at));
                if !grace_left.is_zero() && grace_left < wait_dur {
                    wait_dur = grace_left;
                }
            }
        }
        let (next, _) = shared
            .cv
            .wait_timeout(guard, wait_dur)
            .map_err(|_| OcrError::Failed("等待状态异常".into()))?;
        guard = next;
    }

    match guard.phase {
        SessionPhase::Ready => Ok(()),
        SessionPhase::Failed => Err(OcrError::Failed(
            guard
                .last_error
                .clone()
                .unwrap_or_else(|| "本地 OCR 子进程初始化失败".into()),
        )),
        SessionPhase::Pending => Err(OcrError::Failed("本地 OCR 子进程未就绪".into())),
    }
}

fn wait_task_result(
    shared: &SessionShared,
    task_id: u64,
    timeout: Duration,
) -> Result<OcrResult, String> {
    let deadline = Instant::now() + timeout;
    let mut guard = shared
        .state
        .lock()
        .map_err(|_| "任务状态锁异常".to_string())?;

    loop {
        if let Some(res) = guard.completed.remove(&task_id) {
            return res;
        }
        if guard.phase == SessionPhase::Failed {
            return Err(guard
                .last_error
                .clone()
                .unwrap_or_else(|| "本地 OCR 子进程已断开".into()));
        }
        let now = Instant::now();
        if now >= deadline {
            return Err("本地 OCR 识别超时".into());
        }
        let (next, _) = shared
            .cv
            .wait_timeout(guard, deadline - now)
            .map_err(|_| "等待识别结果异常".to_string())?;
        guard = next;
    }
}

fn send_pb(api: MojoApi, env: *mut c_void, request_id: u32, payload: &[u8]) -> bool {
    let Ok(len) = u32::try_from(payload.len()) else {
        return false;
    };
    if env.is_null() || len == 0 {
        return false;
    }
    unsafe {
        let write_info = (api.create_write_info)(MM_METHOD_PUSH, 0, request_id);
        if write_info.is_null() {
            return false;
        }
        let buf = (api.get_write_request)(write_info, len);
        if buf.is_null() {
            (api.remove_write_info)(write_info);
            return false;
        }
        std::ptr::copy_nonoverlapping(payload.as_ptr(), buf as *mut u8, payload.len());
        (api.send_write_info)(env, write_info)
    }
}

unsafe extern "C" fn cb_read_push(
    request_id: u32,
    request_info: *const c_void,
    user_data: *mut c_void,
) {
    if user_data.is_null() || request_info.is_null() {
        return;
    }
    let shared = &*(user_data as *const SessionShared);
    let mut size: u32 = 0;
    let ptr = (shared.api.get_read_request)(request_info, &mut size);
    let bytes = if !ptr.is_null() && size > 0 {
        std::slice::from_raw_parts(ptr as *const u8, size as usize)
    } else {
        &[]
    };
    handle_push_message(shared, request_id, bytes);
    (shared.api.remove_read_info)(request_info);
}

unsafe extern "C" fn cb_read_noop(
    _request_id: u32,
    request_info: *const c_void,
    user_data: *mut c_void,
) {
    if !user_data.is_null() && !request_info.is_null() {
        let shared = &*(user_data as *const SessionShared);
        (shared.api.remove_read_info)(request_info);
    }
}

unsafe extern "C" fn cb_remote_connect(is_connected: u8, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let shared = &*(user_data as *const SessionShared);
    if let Ok(mut st) = shared.state.lock() {
        if is_connected != 0 {
            st.connected = true;
            st.connected_at.get_or_insert_with(Instant::now);
        } else {
            st.phase = SessionPhase::Failed;
            if st.last_error.is_none() {
                st.last_error = Some("本地 OCR IPC 通道连接失败".into());
            }
        }
        shared.cv.notify_all();
    }
}

unsafe extern "C" fn cb_remote_disconnect(user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let shared = &*(user_data as *const SessionShared);
    if let Ok(mut st) = shared.state.lock() {
        st.phase = SessionPhase::Failed;
        if st.last_error.is_none() {
            st.last_error = Some("本地 OCR 子进程连接已断开".into());
        }
        shared.cv.notify_all();
    }
}

unsafe extern "C" fn cb_process_launched(_user_data: *mut c_void) {}

unsafe extern "C" fn cb_launch_failed(error_code: c_int, user_data: *mut c_void) {
    if user_data.is_null() {
        return;
    }
    let shared = &*(user_data as *const SessionShared);
    if let Ok(mut st) = shared.state.lock() {
        st.phase = SessionPhase::Failed;
        st.last_error = Some(format!("本地 OCR 子进程启动失败（错误码 {error_code}）"));
        shared.cv.notify_all();
    }
}

unsafe extern "C" fn cb_mojo_error(
    error_buf: *const c_void,
    error_size: c_int,
    user_data: *mut c_void,
) {
    if user_data.is_null() {
        return;
    }
    let shared = &*(user_data as *const SessionShared);
    let detail = if !error_buf.is_null() && error_size > 0 {
        let slice = std::slice::from_raw_parts(error_buf as *const u8, error_size as usize);
        String::from_utf8_lossy(slice).trim().to_string()
    } else {
        "未知 Mojo 错误".to_string()
    };
    if let Ok(mut st) = shared.state.lock() {
        st.last_error = Some(detail);
        shared.cv.notify_all();
    }
}

fn handle_push_message(shared: &SessionShared, request_id: u32, payload: &[u8]) {
    if payload.is_empty() {
        return;
    }
    match shared.protocol {
        NativeOcrProtocol::V4Dll => {
            if request_id == REQ_V4_HAND_SHAKE {
                let supported = decode_v4_handshake(payload);
                if let Ok(mut st) = shared.state.lock() {
                    if supported {
                        st.phase = SessionPhase::Ready;
                    } else {
                        st.phase = SessionPhase::Failed;
                        st.last_error = Some("本地 OCR 组件报告不支持当前环境".into());
                    }
                    shared.cv.notify_all();
                }
            } else if request_id == REQ_V4_OCR_RESP {
                let task_hint = peek_v4_task_id(payload);
                let fallback_dims = task_hint
                    .and_then(|id| shared.state.lock().ok()?.pending_dims.remove(&id))
                    .unwrap_or((0, 0));
                if let Some((task_id, res)) = decode_v4_response(payload, fallback_dims) {
                    if let Ok(mut st) = shared.state.lock() {
                        st.completed.insert(task_id, res);
                        shared.cv.notify_all();
                    }
                }
            }
        }
        NativeOcrProtocol::V3Exe => {
            if request_id == REQ_V3_OCR_PUSH {
                let task_hint = peek_v3_task_id(payload);
                let fallback_dims = task_hint
                    .and_then(|id| shared.state.lock().ok()?.pending_dims.remove(&id))
                    .unwrap_or((0, 0));
                match decode_v3_response(payload, fallback_dims) {
                    Some(V3Message::Init(err_code)) => {
                        if let Ok(mut st) = shared.state.lock() {
                            if err_code == 0 {
                                st.phase = SessionPhase::Ready;
                            } else {
                                st.phase = SessionPhase::Failed;
                                st.last_error =
                                    Some(format!("本地 OCR v3 初始化失败（错误码 {err_code}）"));
                            }
                            shared.cv.notify_all();
                        }
                    }
                    Some(V3Message::Result(task_id, res)) => {
                        if let Ok(mut st) = shared.state.lock() {
                            st.completed.insert(task_id, res);
                            shared.cv.notify_all();
                        }
                    }
                    None => {}
                }
            }
        }
    }
}

fn normalize_bounds(result: &mut OcrResult, img_width: u32, img_height: u32) {
    // 某些版本会返回 0..=1 归一化坐标，统一换算回物理像素坐标
    let fw = img_width as f32;
    let fh = img_height as f32;
    if fw <= 1.0 || fh <= 1.0 {
        return;
    }
    let scale_rect = |r: &mut PhysicalRect| {
        if r.width == 0 && r.height == 0 {
            return;
        }
        r.x = r.x.clamp(0, img_width as i32);
        r.y = r.y.clamp(0, img_height as i32);
        r.width = r.width.min(img_width.saturating_sub(r.x.max(0) as u32));
        r.height = r.height.min(img_height.saturating_sub(r.y.max(0) as u32));
    };
    for line in &mut result.lines {
        scale_rect(&mut line.bounds);
        for word in &mut line.words {
            scale_rect(&mut word.bounds);
        }
    }
}
