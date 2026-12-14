//! WASAPI audio device enumeration, microphone capture, and system audio loopback on Windows.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, DEVICE_STATE_ACTIVE,
    IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    STGM_READ,
};
use windows::core::{GUID, PCWSTR};

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const KSDATAFORMAT_SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

#[derive(Clone, Debug)]
pub struct AudioDeviceDesc {
    pub id: String,
    pub name: String,
}

/// Thread-affine COM initialization, shared by the WASAPI and video workers.
pub struct ComGuard(bool, std::marker::PhantomData<std::rc::Rc<()>>);
impl ComGuard {
    pub fn init() -> Self {
        // SAFETY: Standard per-thread COM initialization.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok(), std::marker::PhantomData)
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Paired with successful `CoInitializeEx` on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

unsafe fn device_desc(dev: &IMMDevice) -> Option<AudioDeviceDesc> {
    // SAFETY: Caller holds a valid `IMMDevice` COM pointer.
    unsafe {
        let id_pwstr = dev.GetId().ok()?;
        let id = id_pwstr.to_string().ok().unwrap_or_default();
        CoTaskMemFree(Some(id_pwstr.0.cast()));
        if id.is_empty() {
            return None;
        }
        let name = dev
            .OpenPropertyStore(STGM_READ)
            .ok()
            .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName).ok())
            .map(|prop| prop.to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| id.clone());
        Some(AudioDeviceDesc { id, name })
    }
}

pub fn list_microphones() -> Vec<AudioDeviceDesc> {
    let _com = ComGuard::init();
    // SAFETY: Standard WASAPI COM enumeration of active capture endpoints.
    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        let Ok(collection) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else {
            return Vec::new();
        };
        let count = collection.GetCount().unwrap_or(0);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(dev) = collection.Item(i)
                && let Some(desc) = device_desc(&dev)
            {
                out.push(desc);
            }
        }
        out
    }
}

pub fn default_microphone() -> Option<AudioDeviceDesc> {
    let _com = ComGuard::init();
    // SAFETY: Standard WASAPI query for default console capture endpoint.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = enumerator.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?;
        device_desc(&dev)
    }
}

pub struct AudioCapture {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.thread.take()
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

impl AudioCapture {
    /// Captures microphone (`loopback = false`) or system desktop audio (`loopback = true`).
    /// `on_samples` receives interleaved f32 samples, channel count, and sample rate.
    pub fn start(
        device_id: Option<String>,
        loopback: bool,
        on_samples: impl Fn(&[f32], u32, u32) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let name = if loopback { "phoenix-live-wasapi-loopback" } else { "phoenix-live-wasapi-mic" };
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                crate::process::set_thread_qos(crate::process::ThreadQos::UserInteractive);
                run_capture(device_id.as_deref(), loopback, &flag, &on_samples);
            })
            .ok();
        Self { stop, thread }
    }
}

fn run_capture(
    device_id: Option<&str>,
    loopback: bool,
    stop: &AtomicBool,
    on_samples: &dyn Fn(&[f32], u32, u32),
) {
    let _com = ComGuard::init();
    while !stop.load(Ordering::Relaxed) {
        if let Err(err) = capture_loop(device_id, loopback, stop, on_samples) {
            if !stop.load(Ordering::Relaxed) {
                log::warn!("WASAPI capture error (loopback={loopback}): {err}; retrying");
                for _ in 0..80 {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }
}

fn capture_loop(
    device_id: Option<&str>,
    loopback: bool,
    stop: &AtomicBool,
    on_samples: &dyn Fn(&[f32], u32, u32),
) -> anyhow::Result<()> {
    // SAFETY: Standard WASAPI shared-mode audio capture loop with proper COM buffer release.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = if loopback {
            enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?
        } else if let Some(id) = device_id.filter(|s| !s.is_empty()) {
            let wide: Vec<u16> = id.encode_utf16().chain(std::iter::once(0)).collect();
            enumerator
                .GetDevice(PCWSTR(wide.as_ptr()))
                .or_else(|_| enumerator.GetDefaultAudioEndpoint(eCapture, eConsole))?
        } else {
            enumerator.GetDefaultAudioEndpoint(eCapture, eConsole)?
        };

        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let fmt_ptr = client.GetMixFormat()?;
        let fmt = *fmt_ptr;
        let sample_rate = fmt.nSamplesPerSec;
        let channels = fmt.nChannels.max(1) as u32;
        let bits = fmt.wBitsPerSample;
        let is_float = if fmt.wFormatTag == WAVE_FORMAT_IEEE_FLOAT {
            true
        } else if fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE {
            let ext = *(fmt_ptr as *const WAVEFORMATEXTENSIBLE);
            let sub = ext.SubFormat;
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        } else {
            false
        };
        let is_pcm = fmt.wFormatTag == WAVE_FORMAT_PCM
            || (fmt.wFormatTag == WAVE_FORMAT_EXTENSIBLE && {
                let ext = *(fmt_ptr as *const WAVEFORMATEXTENSIBLE);
                let sub = ext.SubFormat;
                sub == KSDATAFORMAT_SUBTYPE_PCM
            });

        let flags = if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
        // 100ms shared buffer (in 100ns units).
        let init_res = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 1_000_000, 0, fmt_ptr, None);
        CoTaskMemFree(Some(fmt_ptr.cast()));
        init_res?;

        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        let mut scratch = Vec::<f32>::with_capacity(4096);
        while !stop.load(Ordering::Relaxed) {
            let mut packet_frames = capture.GetNextPacketSize().unwrap_or(0);
            if packet_frames == 0 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            while packet_frames > 0 && !stop.load(Ordering::Relaxed) {
                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut buf_flags = 0u32;
                if capture
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut buf_flags, None, None)
                    .is_err()
                {
                    break;
                }
                let total_samples = (num_frames as usize) * (channels as usize);
                scratch.clear();
                let silent = (buf_flags & 2) != 0; // AUDCLNT_BUFFERFLAGS_SILENT
                if silent || data_ptr.is_null() {
                    scratch.resize(total_samples, 0.0);
                } else if is_float && bits == 32 {
                    let slice = std::slice::from_raw_parts(data_ptr.cast::<f32>(), total_samples);
                    scratch.extend_from_slice(slice);
                } else if is_pcm && bits == 16 {
                    let slice = std::slice::from_raw_parts(data_ptr.cast::<i16>(), total_samples);
                    scratch.extend(slice.iter().map(|&s| f32::from(s) / 32768.0));
                } else if is_pcm && bits == 32 {
                    let slice = std::slice::from_raw_parts(data_ptr.cast::<i32>(), total_samples);
                    scratch.extend(slice.iter().map(|&s| (s as f64 / 2147483648.0) as f32));
                } else {
                    scratch.resize(total_samples, 0.0);
                }
                let _ = capture.ReleaseBuffer(num_frames);
                if !scratch.is_empty() {
                    on_samples(&scratch, channels, sample_rate);
                }
                packet_frames = capture.GetNextPacketSize().unwrap_or(0);
            }
        }
        let _ = client.Stop();
        Ok(())
    }
}
