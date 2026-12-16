//! WebView2 overlay. All COM objects and the hidden host belong to one STA worker.
use anyhow::{Context, Result, ensure};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, *};
use windows::{
    Win32::{
        Foundation::{HGLOBAL, HWND, RECT},
        System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, STATFLAG_NONAME, STATSTG,
            STREAM_SEEK_SET, StructuredStorage::CreateStreamOnHGlobal,
        },
        UI::WindowsAndMessaging::*,
    },
    core::{HSTRING, Interface, PCWSTR, w},
};

struct Host(HWND);
impl Drop for Host {
    fn drop(&mut self) {
        // SAFETY: the host is destroyed on the creating STA.
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}
struct Controller(ICoreWebView2Controller);
impl Drop for Controller {
    fn drop(&mut self) {
        // SAFETY: the host and STA outlive the controller.
        unsafe {
            let _ = self.0.Close();
        }
    }
}
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: exactly one successful CoInitializeEx per guard.
        unsafe {
            CoUninitialize();
        }
    }
}

fn pump(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Acquire), "overlay stopped");
    // SAFETY: process the current worker's messages only.
    unsafe {
        let mut msg = MSG::default();
        for _ in 0..64 {
            if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                break;
            }
            ensure!(msg.message != WM_QUIT, "host closed");
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
fn wait<T>(rx: mpsc::Receiver<T>, stop: &AtomicBool) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        pump(stop)?;
        match rx.try_recv() {
            Ok(value) => return Ok(value),
            Err(mpsc::TryRecvError::Disconnected) => anyhow::bail!("overlay callback closed"),
            _ => {}
        }
        ensure!(Instant::now() < deadline, "overlay timeout");
        std::thread::sleep(Duration::from_millis(2));
    }
}

pub struct Overlay<'a> {
    pub url: &'a str,
    pub script: &'a str,
    pub profile: &'a std::path::Path,
    pub size: (u32, u32),
    pub fps: u32,
}

pub fn run(
    page: Overlay<'_>,
    stop: &AtomicBool,
    active: &AtomicBool,
    mut publish: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let (width, height) = page.size;
    ensure!((16..=4096).contains(&width) && (16..=4096).contains(&height));
    // SAFETY: dedicated STA, synchronous message loop and owned COM references.
    // Callbacks retain only channels. No borrowed pointers outlive API calls.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apt = Apartment;
        let host = Host(CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Phoenix overlay"),
            WS_POPUP,
            0,
            0,
            width as i32,
            height as i32,
            None,
            None,
            None,
            None,
        )?);
        let (tx, rx) = mpsc::channel();
        let ready =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
                let _ = tx.send(hr.map(|_| env));
                Ok(())
            }));
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &HSTRING::from(page.profile.as_os_str()),
            None,
            &ready,
        )?;
        let env = wait(rx, stop)??.context("missing WebView2 runtime")?;
        let (tx, rx) = mpsc::channel();
        let created =
            CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, c| {
                let _ = tx.send(hr.map(|_| c));
                Ok(())
            }));
        env.CreateCoreWebView2Controller(host.0, &created)?;
        let ctrl = Controller(wait(rx, stop)??.context("missing browser controller")?);
        let scale = ctrl.0.cast::<ICoreWebView2Controller3>()?;
        scale.SetShouldDetectMonitorScaleChanges(false)?;
        scale.SetRasterizationScale(1.0)?;
        ctrl.0.SetBounds(RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        })?;
        ctrl.0
            .cast::<ICoreWebView2Controller2>()?
            .SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                A: 0,
                R: 0,
                G: 0,
                B: 0,
            })?;
        ctrl.0.SetIsVisible(true)?;
        let web = ctrl.0.CoreWebView2()?;
        web.cast::<ICoreWebView2_8>()?.SetIsMuted(true)?;
        let settings = web.Settings()?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetAreHostObjectsAllowed(false)?;
        settings.SetIsWebMessageEnabled(false)?;
        settings.SetIsBuiltInErrorPageEnabled(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        let mut token = 0;
        web.cast::<ICoreWebView2_18>()?
            .add_LaunchingExternalUriScheme(
                &LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| {
                    if let Some(a) = args {
                        a.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        web.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(a) = args {
                    a.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(a) = args {
                    a.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(|_, args| {
                if let Some(a) = args {
                    a.SetCancel(true)?;
                    a.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        let (tx, rx) = mpsc::channel();
        web.AddScriptToExecuteOnDocumentCreated(
            &HSTRING::from(page.script),
            &AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |hr, _| {
                let _ = tx.send(hr);
                Ok(())
            })),
        )?;
        wait(rx, stop)??;
        let (tx, rx) = mpsc::channel();
        web.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let mut success = windows::core::BOOL::default();
                if let Some(a) = args {
                    a.IsSuccess(&mut success)?;
                }
                let _ = tx.send(success.as_bool());
                Ok(())
            })),
            &mut token,
        )?;
        web.Navigate(&HSTRING::from(page.url))?;
        ensure!(wait(rx, stop)?, "overlay navigation failed");
        web.remove_NavigationCompleted(token)?;
        let interval = Duration::from_secs_f64(1.0 / page.fps.clamp(1, 60) as f64);
        let mut due = Instant::now();
        let mut png = Vec::new();
        while !stop.load(Ordering::Acquire) {
            pump(stop)?;
            if !active.load(Ordering::Relaxed) || Instant::now() < due {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            due = Instant::now() + interval;
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let (tx, rx) = mpsc::channel();
            web.CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &CapturePreviewCompletedHandler::create(Box::new(move |hr| {
                    let _ = tx.send(hr);
                    Ok(())
                })),
            )?;
            wait(rx, stop)??;
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            ensure!(
                stat.cbSize > 0 && stat.cbSize <= 96 * 1024 * 1024,
                "invalid snapshot length"
            );
            png.resize(stat.cbSize as usize, 0u8);
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut read = 0;
            stream
                .Read(png.as_mut_ptr().cast(), png.len() as u32, Some(&mut read))
                .ok()?;
            ensure!(read as usize == png.len(), "truncated snapshot");
            publish(&png)?;
        }
    }
    Ok(())
}
