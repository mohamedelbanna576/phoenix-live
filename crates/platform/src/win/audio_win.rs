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
    /// With loopback, a supplied path selects only that application tree.
    /// Without a path, loopback captures the default playback device.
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
        let result = match (loopback, device_id) {
            (true, Some(path)) => application_loop(path, stop, on_samples),
            _ => capture_loop(device_id, loopback, stop, on_samples),
        };
        if let Err(err) = result {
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

#[windows::core::implement(windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler)]
struct ActivationDone(std::sync::mpsc::Sender<()>);

impl windows::Win32::Media::Audio::IActivateAudioInterfaceCompletionHandler_Impl for ActivationDone_Impl {
    fn ActivateCompleted(
        &self,
        _: windows::core::Ref<windows::Win32::Media::Audio::IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

/// The callback only signals completion. COM interfaces stay on the capture worker.
fn process_client(pid: u32, stop: &AtomicBool) -> anyhow::Result<IAudioClient> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::{
        Com::{BLOB, StructuredStorage::*},
        Variant::VT_BLOB,
    };
    use windows::core::{HRESULT, Interface};
    anyhow::ensure!(pid != 0);
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob = BLOB { cbSize: std::mem::size_of_val(&params) as u32, pBlobData: (&raw mut params).cast() };
    // windows-rs calls PropVariantClear on drop. The blob borrows stack memory.
    let variant = std::mem::ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                Anonymous: PROPVARIANT_0_0_0 { blob },
                ..Default::default()
            }),
        },
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let callback: IActivateAudioInterfaceCompletionHandler = ActivationDone(tx).into();
    // SAFETY: activation copies the borrowed PROPVARIANT. The blob points at a
    // fully initialized stack value and must never be cleared with PropVariantClear.
    unsafe {
        let op = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*variant),
            &callback,
        )?;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            anyhow::ensure!(!stop.load(Ordering::Relaxed), "activation stopped");
            if rx.recv_timeout(Duration::from_millis(25)).is_ok() {
                break;
            }
            anyhow::ensure!(std::time::Instant::now() < deadline, "process activation timed out");
        }
        let mut result = HRESULT::default();
        let mut object = None;
        op.GetActivateResult(&mut result, &mut object)?;
        result.ok()?;
        Ok(object.ok_or_else(|| anyhow::anyhow!("no process audio interface"))?.cast()?)
    }
}

fn capture_process(
    pid: u32,
    stop: &AtomicBool,
    alive: impl Fn() -> bool,
    on_samples: &dyn Fn(&[f32], u32, u32),
) -> anyhow::Result<()> {
    use windows::Win32::Media::Audio::WAVEFORMATEX;
    let client = process_client(pid, stop)?;
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM,
        nChannels: 2,
        nSamplesPerSec: 48000,
        nAvgBytesPerSec: 192000,
        nBlockAlign: 4,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    // SAFETY: the virtual loopback client accepts explicit stereo PCM. The client
    // owns each packet until ReleaseBuffer. Pass only copied samples downstream.
    unsafe {
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 1_000_000, 0, &format, None)?;
        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        let mut samples = Vec::with_capacity(client.GetBufferSize()? as usize * 2);
        while !stop.load(Ordering::Acquire) && alive() {
            if capture.GetNextPacketSize()? == 0 {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            let (mut data, mut frames, mut flags) = (std::ptr::null_mut(), 0, 0);
            capture.GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            samples.clear();
            let len = frames as usize * 2;
            if flags & 2 != 0 || data.is_null() {
                samples.resize(len, 0.0);
            } else {
                let raw = std::slice::from_raw_parts(data.cast::<i16>(), len);
                samples.extend(raw.iter().map(|x| *x as f32 / 32768.0));
            }
            capture.ReleaseBuffer(frames)?;
            if !samples.is_empty() && !stop.load(Ordering::Acquire) {
                on_samples(&samples, 2, 48000);
            }
        }
        client.Stop()?;
    }
    Ok(())
}

fn application_loop(path: &str, stop: &AtomicBool, on_samples: &dyn Fn(&[f32], u32, u32)) -> anyhow::Result<()> {
    let windows = super::cg::enumerate_windows();
    let mut matches = windows.iter().filter(|w| !path.is_empty() && w.executable == path);
    let window = matches.next().ok_or_else(|| anyhow::anyhow!("waiting for selected application"))?;
    let (id, pid) = (window.id, window.pid);
    anyhow::ensure!(matches.all(|other| other.pid == pid), "ambiguous application processes");
    anyhow::ensure!(super::cg::window_pid(id) == pid, "application closed");
    capture_process(pid, stop, || super::cg::window_pid(id) == pid, on_samples)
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

#[cfg(test)]
#[test]
#[ignore = "Windows process loopback, Python and an active audio endpoint. Plays a quiet test tone."]
fn process_only_captures_selected_tone() -> anyhow::Result<()> {
    use std::{
        cell::RefCell,
        process::{Child, Command},
        time::Instant,
    };
    struct Tone(Child);
    impl Drop for Tone {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn launch(hz: &str) -> anyhow::Result<Tone> {
        Ok(Tone(
            Command::new("python")
                .args([
                    "-c",
                    r#"
import io, math, struct, sys, wave, winsound
buf = io.BytesIO()
with wave.open(buf,'wb') as out:
    out.setparams((1,2,48000,0,'NONE','NONE'))
    hz = int(sys.argv[1])
    block = b''.join(struct.pack('<h',int(160*math.sin(i*math.tau*hz/48000))) for i in range(48000))
    out.writeframes(block*6)
winsound.PlaySound(buf.getvalue(), winsound.SND_MEMORY)
"#,
                    hz,
                ])
                .spawn()?,
        ))
    }
    let _com = ComGuard::init();
    let first = launch("440")?;
    let second = launch("880")?;
    for (pid, target, other) in [(first.0.id(), 440.0, 880.0), (second.0.id(), 880.0, 440.0)] {
        let samples = RefCell::new(Vec::new());
        let until = Instant::now() + Duration::from_millis(1600);
        capture_process(pid, &AtomicBool::new(false), || Instant::now() < until, &|data, ch, rate| {
            assert_eq!((ch, rate), (2, 48000));
            samples.borrow_mut().extend(data.iter().step_by(2).copied());
        })?;
        let samples = samples.into_inner();
        assert!(samples.len() > 24000, "only {} samples", samples.len());
        let level = |freq: f64| {
            let mut xy = (0.0, 0.0);
            for (i, &v) in samples.iter().enumerate() {
                let (x, y) = (freq * std::f64::consts::TAU * i as f64 / 48000.0).sin_cos();
                xy.0 += v as f64 * x;
                xy.1 += v as f64 * y;
            }
            xy.0.hypot(xy.1) / samples.len() as f64
        };
        let (signal, bleed) = (level(target), level(other));
        assert!(signal > 0.00001 && signal > bleed * 10.0, "{target} Hz {signal}, other {bleed}");
    }
    Ok(())
}
