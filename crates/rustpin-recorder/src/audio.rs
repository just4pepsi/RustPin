use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use tracing::warn;
use windows::Win32::Media::Audio::{
    eCapture, eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
    MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, WAVEFORMATEX, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: u16 = 2;
pub const AUDIO_BITS_PER_SAMPLE: u16 = 16;

/// 录屏音频采集模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSource {
    None,
    System,
    Microphone,
    Both,
}

impl AudioSource {
    pub const ALL: [Self; 4] = [Self::None, Self::System, Self::Microphone, Self::Both];

    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "不录制声音",
            Self::System => "系统声音",
            Self::Microphone => "麦克风",
            Self::Both => "系统 + 麦克风",
        }
    }
}

/// 16-bit 立体声 PCM 饱和混音（写入 `dst`）。
pub fn mix_pcm16_into(dst: &mut [i16], src: &[i16]) {
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d = (*d as i32 + s as i32).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    }
}

const MAX_BUFFERED_SAMPLES: usize = AUDIO_SAMPLE_RATE as usize * AUDIO_CHANNELS as usize * 4;

/// 基于 Windows 原生 WASAPI 的音频采集器，统一输出 48 kHz / 16-bit / 双声道 PCM。
pub struct AudioCapturer {
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    sys_buf: Arc<Mutex<VecDeque<i16>>>,
    mic_buf: Arc<Mutex<VecDeque<i16>>>,
    has_sys: bool,
    has_mic: bool,
    threads: Vec<JoinHandle<()>>,
}

impl AudioCapturer {
    pub fn start(source: AudioSource) -> Option<Self> {
        if source == AudioSource::None {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let sys_buf = Arc::new(Mutex::new(VecDeque::with_capacity(48_000)));
        let mic_buf = Arc::new(Mutex::new(VecDeque::with_capacity(48_000)));

        let want_sys = matches!(source, AudioSource::System | AudioSource::Both);
        let want_mic = matches!(source, AudioSource::Microphone | AudioSource::Both);

        let mut threads = Vec::new();
        let mut has_sys = false;
        let mut has_mic = false;

        if want_sys {
            let (tx, rx) = std::sync::mpsc::channel();
            let stop_c = Arc::clone(&stop);
            let paused_c = Arc::clone(&paused);
            let buf_c = Arc::clone(&sys_buf);
            let handle = thread::spawn(move || {
                run_wasapi_loop(true, stop_c, paused_c, buf_c, tx);
            });
            if rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false) {
                has_sys = true;
                threads.push(handle);
            } else {
                let _ = handle.join();
            }
        }

        if want_mic {
            let (tx, rx) = std::sync::mpsc::channel();
            let stop_c = Arc::clone(&stop);
            let paused_c = Arc::clone(&paused);
            let buf_c = Arc::clone(&mic_buf);
            let handle = thread::spawn(move || {
                run_wasapi_loop(false, stop_c, paused_c, buf_c, tx);
            });
            if rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false) {
                has_mic = true;
                threads.push(handle);
            } else {
                let _ = handle.join();
            }
        }

        if !has_sys && !has_mic {
            return None;
        }

        Some(Self {
            stop,
            paused,
            sys_buf,
            mic_buf,
            has_sys,
            has_mic,
            threads,
        })
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// 取出已采集并完成混音的 16-bit 立体声 PCM 字节流（长度恒为 4 的整数倍）。
    pub fn drain_pcm_bytes(&self) -> Vec<u8> {
        let mut out_samples: Vec<i16> = match (self.has_sys, self.has_mic) {
            (true, false) => drain_all(&self.sys_buf),
            (false, true) => drain_all(&self.mic_buf),
            (true, true) => {
                let (mut sys_g, mut mic_g) = (
                    self.sys_buf.lock().unwrap_or_else(|e| e.into_inner()),
                    self.mic_buf.lock().unwrap_or_else(|e| e.into_inner()),
                );
                let count = sys_g.len().min(mic_g.len()) & !1;
                if count == 0 {
                    return Vec::new();
                }
                let mut mixed: Vec<i16> = sys_g.drain(..count).collect();
                let mic_chunk: Vec<i16> = mic_g.drain(..count).collect();
                mix_pcm16_into(&mut mixed, &mic_chunk);
                mixed
            }
            (false, false) => Vec::new(),
        };
        if !out_samples.len().is_multiple_of(2) {
            out_samples.pop();
        }
        let mut bytes = Vec::with_capacity(out_samples.len() * 2);
        for s in out_samples {
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        bytes
    }

    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for h in self.threads.drain(..) {
            let _ = h.join();
        }
    }
}

impl Drop for AudioCapturer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for h in self.threads.drain(..) {
            let _ = h.join();
        }
    }
}

fn drain_all(buf: &Mutex<VecDeque<i16>>) -> Vec<i16> {
    let mut g = buf.lock().unwrap_or_else(|e| e.into_inner());
    let even_len = g.len() & !1;
    g.drain(..even_len).collect()
}

fn push_samples(buf: &Mutex<VecDeque<i16>>, samples: &[i16]) {
    let mut g = buf.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() + samples.len() > MAX_BUFFERED_SAMPLES {
        let drop_n = (g.len() + samples.len() - MAX_BUFFERED_SAMPLES) & !1;
        let actual = drop_n.min(g.len());
        g.drain(..actual);
    }
    g.extend(samples.iter().copied());
}

fn run_wasapi_loop(
    loopback: bool,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    out_buf: Arc<Mutex<VecDeque<i16>>>,
    ready_tx: std::sync::mpsc::Sender<bool>,
) {
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let init_res = init_wasapi_client(loopback);
        let Ok((client, capture)) = init_res else {
            let _ = ready_tx.send(false);
            if com_ok {
                CoUninitialize();
            }
            return;
        };

        let _ = ready_tx.send(true);
        // 10ms 对应的 48kHz 双声道采样数（用于系统回环完全静音时补齐连续时间线）
        let silence_chunk =
            vec![0i16; (AUDIO_SAMPLE_RATE / 100) as usize * AUDIO_CHANNELS as usize];

        while !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(10));
            let is_paused = paused.load(Ordering::Relaxed);
            let mut got_any = false;

            loop {
                let Ok(packet_frames) = capture.GetNextPacketSize() else {
                    break;
                };
                if packet_frames == 0 {
                    break;
                }
                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut num_frames: u32 = 0;
                let mut flags: u32 = 0;
                if capture
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .is_err()
                {
                    break;
                }
                if num_frames > 0 && !is_paused {
                    got_any = true;
                    let sample_count = num_frames as usize * AUDIO_CHANNELS as usize;
                    if (flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data_ptr.is_null() {
                        let zeros = vec![0i16; sample_count];
                        push_samples(&out_buf, &zeros);
                    } else {
                        let raw = std::slice::from_raw_parts(data_ptr, sample_count * 2);
                        let mut pcm = Vec::with_capacity(sample_count);
                        for ch in raw.as_chunks::<2>().0 {
                            pcm.push(i16::from_le_bytes(*ch));
                        }
                        push_samples(&out_buf, &pcm);
                    }
                }
                let _ = capture.ReleaseBuffer(num_frames);
            }

            if loopback && !got_any && !is_paused {
                push_samples(&out_buf, &silence_chunk);
            }
        }

        let _ = client.Stop();
        drop(capture);
        drop(client);
        if com_ok {
            CoUninitialize();
        }
    }
}

unsafe fn init_wasapi_client(
    loopback: bool,
) -> windows::core::Result<(IAudioClient, IAudioCaptureClient)> {
    let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let flow = if loopback { eRender } else { eCapture };
    let device = enumerator.GetDefaultAudioEndpoint(flow, eConsole)?;
    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;

    let block_align = AUDIO_CHANNELS * (AUDIO_BITS_PER_SAMPLE / 8);
    let wf = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: AUDIO_CHANNELS,
        nSamplesPerSec: AUDIO_SAMPLE_RATE,
        nAvgBytesPerSec: AUDIO_SAMPLE_RATE * block_align as u32,
        nBlockAlign: block_align,
        wBitsPerSample: AUDIO_BITS_PER_SAMPLE,
        cbSize: 0,
    };

    let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
    if loopback {
        flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
    }

    // 100ms 共享缓冲（单位：100ns）
    if let Err(err) = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, &wf, None) {
        warn!(loopback, "WASAPI audio client init failed: {err}");
        return Err(err);
    }
    let capture: IAudioCaptureClient = client.GetService()?;
    client.Start()?;
    Ok((client, capture))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_pcm16_clamps_without_overflow() {
        let mut dst = [20_000i16, -25_000, 1000, -500];
        let src = [20_000i16, -20_000, 500, 500];
        mix_pcm16_into(&mut dst, &src);
        assert_eq!(dst, [i16::MAX, i16::MIN, 1500, 0]);
    }
}
