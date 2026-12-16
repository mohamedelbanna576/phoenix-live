//! Muted visual overlays rendered by a sandboxed WebView2 process.
use super::capture::FrameSlot;
use crate::config::BrowserSource;
use platform::{
    cv::PixelBuffer,
    web_overlay::{self, Overlay},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use url::Url;

fn overlay_url(source: &BrowserSource) -> Option<Url> {
    let raw = source.url.trim();
    let path = std::path::Path::new(raw);
    let url = if path.is_absolute() {
        Url::from_file_path(path).ok()?
    } else {
        Url::parse(&source.resolved_url()?).ok()?
    };
    match url.scheme() {
        "https" | "http"
            if url.host().is_some() && url.username().is_empty() && url.password().is_none() =>
        {
            Some(url)
        }
        "file" if url.host().is_none() => {
            let file = url.to_file_path().ok()?;
            let ext = file.extension()?.to_str()?;
            if !(ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
                || !file.is_file()
            {
                return None;
            }
            Some(url)
        }
        _ => None,
    }
}

pub struct BrowserCapture {
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl BrowserCapture {
    pub fn start(source: &BrowserSource, slot: Arc<FrameSlot>, active: Arc<AtomicBool>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let Some(url) = overlay_url(source) else {
            return Self { stop, worker: None };
        };
        let cancel = stop.clone();
        let size = (source.width.clamp(16, 4096), source.height.clamp(16, 4096));
        let fps = source.fps;
        let css = serde_json::to_string(&source.css).unwrap_or_default();
        let script = format!(
            r#"if (window === window.top) {{
            document.addEventListener('DOMContentLoaded', () => {{
                const style = document.createElement('style');
                style.textContent = {css};
                document.head.appendChild(style);
            }}, {{once:true}});
        }}"#
        );
        let worker = std::thread::Builder::new()
            .name("phoenix-web".into())
            .spawn(move || {
                let Ok(profile) = tempfile::Builder::new().prefix("phoenix-web-").tempdir() else {
                    log::warn!("Browser profile unavailable");
                    return;
                };
                while !cancel.load(Ordering::Acquire) {
                    if !active.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(50));
                        continue;
                    }
                    let page = Overlay {
                        url: url.as_str(),
                        profile: profile.path(),
                        size,
                        fps,
                        script: &script,
                    };
                    let result = web_overlay::run(page, &cancel, &active, |png| {
                        let image =
                            image::load_from_memory_with_format(png, image::ImageFormat::Png)?
                                .into_rgba8();
                        let (w, h) = image.dimensions();
                        let mut bytes = image.into_raw();
                        for pixel in bytes.chunks_exact_mut(4) {
                            pixel.swap(0, 2);
                        }
                        if let Some(frame) = PixelBuffer::new_bgra(w as usize, h as usize, bytes) {
                            slot.publish(frame);
                        }
                        Ok(())
                    });
                    if cancel.load(Ordering::Acquire) {
                        break;
                    }
                    slot.clear_live_frame();
                    if result.is_err() {
                        log::warn!("WebView2 overlay unavailable. Retrying in five seconds.");
                    }
                    for _ in 0..100 {
                        if cancel.load(Ordering::Acquire) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            })
            .ok();
        Self { stop, worker }
    }
}

impl Drop for BrowserCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
#[test]
fn browser_rejects_unsafe_locations_without_publishing_urls() {
    for raw in [
        "",
        "javascript://alert(1)",
        "file://server/overlay.html",
        "data:text/html,private",
        "https://name:pass@example.com/",
    ] {
        let source = BrowserSource {
            url: raw.into(),
            ..Default::default()
        };
        assert!(overlay_url(&source).is_none());
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires WebView2 runtime and interactive Windows desktop"]
fn webview_renders_local_animation_css_and_transparency() {
    let dir = tempfile::tempdir().unwrap();
    let html = dir.path().join("overlay #1.html");
    std::fs::write(&html,r#"<html><head></head><body><div></div>
        <script>setInterval(()=>document.querySelector('div').classList.toggle('on'),300)</script></body></html>"#).unwrap();
    let source=BrowserSource {url:html.to_string_lossy().into_owned(),width:320,height:180,fps:15,
        css:"body{margin:0;background:transparent}div{width:100px;height:100px;background:red}div.on{background:lime}".into()};
    let slot = Arc::new(FrameSlot::default());
    let active = Arc::new(AtomicBool::new(true));
    let capture = BrowserCapture::start(&source, slot.clone(), active.clone());
    let start = std::time::Instant::now();
    let (mut red, mut green) = (false, false);
    while start.elapsed() < Duration::from_secs(18) {
        if let Some(frame) = slot.get() {
            assert_eq!((frame.width(), frame.height()), (320, 180));
            let i = frame.stride() * 40 + 40 * 4;
            let bytes = frame.bgra();
            red |= bytes[i..i + 4] == [0, 0, 255, 255];
            green |= bytes[i..i + 4] == [0, 255, 0, 255];
            if red && green {
                assert_eq!(bytes[frame.stride() * 140 + 200 * 4 + 3], 0);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    assert!(
        red && green,
        "overlay animation did not deliver both colors"
    );
    active.store(false, Ordering::Release);
    std::thread::sleep(Duration::from_millis(300));
    let generation = slot.generation();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(slot.generation(), generation);
    drop(capture);
}
