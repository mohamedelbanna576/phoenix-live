//! Windows Direct3D 11 GPU compositor with automatic CPU BGRA fallback.
//!
//! Renders all scene layers (displays, windows, cameras, videos, images, colors,
//! text, countdowns, chat feed, featured chat highlight, Twitch alerts) with
//! crop, contain scaling, opacity, rounded corners, borders, drop shadows,
//! video filters, and transitions directly on the shared studio D3D11 GPU device.
//! Falls back transparently to CPU BGRA rasterization if D3D11 is disabled or unavailable.

use super::sys::PixelBuffer;
use crate::config::{
    ChatFeed, ChatHighlight, ChatMessage, ChatOverlayStyle, Countdown, CountdownFont,
    CountdownWeight, Effects, KeyMode, Mask, Scene, Source, SourceKind, TransitionKind,
    TwitchAlert, TwitchAlertEvent, TwitchAlertStyle, contain,
};
use platform::d3d_compositor::{
    D3dCompositor, GpuLayer, GpuLayerFilters, GpuLayerShape, GpuLayerSource, GpuTransitionKind,
};
use platform::d3d_device::{D3dStudioDevice, gpu_acceleration_enabled};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

#[allow(dead_code)]
pub struct SourceFrame {
    pub frame: PixelBuffer,
    pub person: Option<PixelBuffer>,
}

#[derive(Clone)]
enum LayerContent {
    Color(u32),
    Frame(PixelBuffer),
}

#[derive(Clone, Copy)]
struct Shape {
    radius: f32,
    border: f32,
    border_rgb: u32,
    shadow: bool,
}

#[derive(Clone)]
pub struct Layer {
    content: LayerContent,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    opacity: f32,
    region: [f32; 4],
    rotation_deg: f32,
    flip_h: bool,
    flip_v: bool,
    shape: Option<Shape>,
    filters: GpuLayerFilters,
}

const FULL_REGION: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Program,
    Preview(u32, u32),
}

#[derive(Clone)]
pub struct MetalResources {
    pub adapter_name: String,
    pub studio: Option<Arc<D3dStudioDevice>>,
}

impl MetalResources {
    pub fn prepare() -> Option<Self> {
        if gpu_acceleration_enabled() {
            match D3dStudioDevice::shared() {
                Ok(studio) => {
                    let adapter_name = studio.adapter_name().to_string();
                    return Some(Self { adapter_name, studio: Some(studio) });
                }
                Err(err) => {
                    log::warn!("Direct3D 11 studio device unavailable; falling back to CPU compositor: {err:#}");
                }
            }
        }
        let adapter_name = platform::gpu_win::primary_adapter_name()
            .unwrap_or_else(|| "DirectX / Windows Graphics".to_string());
        Some(Self { adapter_name, studio: None })
    }
}

pub struct PendingRender {
    buffer: PixelBuffer,
    preview: Option<PixelBuffer>,
}

pub struct TwitchLayers {
    pub layers: Vec<Layer>,
    pub preview_only: bool,
}

#[derive(Clone, PartialEq)]
struct LayerKey {
    id_or_color: u64,
    is_color: bool,
    rect_bits: [u32; 4],
    opacity_bits: u32,
    region_bits: [u32; 4],
    transform_bits: (u32, bool, bool),
    shape_bits: Option<(u32, u32, u32, bool)>,
    filter_bits: [u32; 11],
}

fn filters_from_effects(fx: &Effects) -> GpuLayerFilters {
    let key_mode = match fx.key_mode {
        KeyMode::None => 0,
        KeyMode::Chroma => 1,
        KeyMode::Color => 2,
        KeyMode::Luma => 3,
    };
    GpuLayerFilters {
        brightness: fx.brightness,
        contrast: fx.contrast,
        saturation: fx.saturation,
        gamma: fx.gamma,
        hue_deg: fx.hue_deg,
        sharpen: fx.sharpen,
        key_mode,
        key_rgb: fx.key_rgb,
        key_similarity: fx.key_similarity,
        key_smoothness: fx.key_smoothness,
        key_spill: fx.key_spill,
        luma_min: fx.key_similarity,
        luma_max: 1.0,
    }
}

fn layer_keys(layers: &[Layer]) -> Vec<LayerKey> {
    layers
        .iter()
        .map(|l| {
            let (is_color, id_or_color) = match &l.content {
                LayerContent::Color(rgb) => (true, u64::from(*rgb)),
                LayerContent::Frame(buf) => (false, buf.id()),
            };
            let f = l.filters;
            LayerKey {
                id_or_color,
                is_color,
                rect_bits: [l.x.to_bits(), l.y.to_bits(), l.w.to_bits(), l.h.to_bits()],
                opacity_bits: l.opacity.to_bits(),
                region_bits: [
                    l.region[0].to_bits(),
                    l.region[1].to_bits(),
                    l.region[2].to_bits(),
                    l.region[3].to_bits(),
                ],
                transform_bits: (l.rotation_deg.to_bits(), l.flip_h, l.flip_v),
                shape_bits: l.shape.map(|s| (s.radius.to_bits(), s.border.to_bits(), s.border_rgb, s.shadow)),
                filter_bits: [
                    f.brightness.to_bits(),
                    f.contrast.to_bits(),
                    f.saturation.to_bits(),
                    f.gamma.to_bits(),
                    f.hue_deg.to_bits(),
                    f.sharpen.to_bits(),
                    f.key_mode,
                    f.key_rgb,
                    f.key_similarity.to_bits(),
                    f.key_smoothness.to_bits(),
                    f.key_spill.to_bits(),
                ],
            }
        })
        .collect()
}

fn to_gpu_layers(layers: &[Layer]) -> Vec<GpuLayer<'_>> {
    layers
        .iter()
        .map(|l| GpuLayer {
            source: match &l.content {
                LayerContent::Color(rgb) => GpuLayerSource::Color(*rgb),
                LayerContent::Frame(buf) => GpuLayerSource::Frame(buf),
            },
            x: l.x,
            y: l.y,
            w: l.w,
            h: l.h,
            opacity: l.opacity,
            region: l.region,
            rotation_deg: l.rotation_deg,
            flip_h: l.flip_h,
            flip_v: l.flip_v,
            shape: l.shape.map(|s| GpuLayerShape {
                radius: s.radius,
                border_width: s.border,
                border_rgb: s.border_rgb,
                shadow: s.shadow,
            }),
            filters: l.filters,
        })
        .collect()
}

pub struct Compositor {
    metal: MetalResources,
    gpu: Option<D3dCompositor>,
    canvas: (u32, u32),
    pub chat_rect: Option<(f32, f32, f32, f32)>,
    pub native_sizes: HashMap<u64, (f32, f32)>,
    chat_highlight: Option<Arc<ChatHighlight>>,
    twitch_alert: Option<Arc<TwitchAlert>>,
    twitch_layers: Option<TwitchLayers>,
    feed_messages: Arc<Vec<ChatMessage>>,
    feed_live: bool,
    image_cache: HashMap<String, Option<PixelBuffer>>,
    text_cache: HashMap<(u64, String, u32, u32), Option<PixelBuffer>>,
    last_render: Option<(Vec<LayerKey>, (u32, u32), Option<(u32, u32)>, PixelBuffer, Option<PixelBuffer>)>,
    sizes_changed: bool,
    clock: Instant,
}

impl Compositor {
    pub fn new(metal: MetalResources) -> Self {
        let gpu = metal.studio.as_ref().and_then(|studio| match D3dCompositor::new(Arc::clone(studio)) {
            Ok(c) => {
                log::info!("Direct3D 11 GPU compositor active on {}", c.adapter_name());
                Some(c)
            }
            Err(err) => {
                log::warn!("Direct3D 11 GPU compositor init failed; falling back to CPU: {err:#}");
                None
            }
        });
        Self {
            metal,
            gpu,
            canvas: (1920, 1080),
            chat_rect: None,
            native_sizes: HashMap::new(),
            chat_highlight: None,
            twitch_alert: None,
            twitch_layers: None,
            feed_messages: Arc::new(Vec::new()),
            feed_live: false,
            image_cache: HashMap::new(),
            text_cache: HashMap::new(),
            last_render: None,
            sizes_changed: false,
            clock: Instant::now(),
        }
    }

    pub fn renderer(&self) -> super::gpu::Renderer {
        let registry_id = if self.gpu.is_some() {
            self.metal.studio.as_ref().map_or(1, |s| s.adapter_luid().max(1))
        } else {
            0
        };
        super::gpu::Renderer::Metal { name: self.metal.adapter_name.clone(), registry_id }
    }

    /// Enables or disables Direct3D 11 GPU compositing at runtime (returns true if changed).
    pub fn set_gpu_enabled(&mut self, enabled: bool) -> bool {
        let effective = enabled && gpu_acceleration_enabled();
        if effective && self.gpu.is_none() {
            if let Ok(studio) = D3dStudioDevice::shared()
                && let Ok(comp) = D3dCompositor::new(Arc::clone(&studio))
            {
                log::info!("Direct3D 11 GPU compositor enabled on {}", comp.adapter_name());
                self.metal.adapter_name = studio.adapter_name().to_string();
                self.metal.studio = Some(studio);
                self.gpu = Some(comp);
                self.last_render = None;
                return true;
            }
        } else if !effective && self.gpu.is_some() {
            log::info!("Direct3D 11 GPU compositor disabled; using CPU BGRA fallback");
            self.gpu = None;
            self.last_render = None;
            return true;
        }
        false
    }

    fn recover_gpu_if_removed(&mut self) {
        if let Some(gpu) = &self.gpu
            && gpu.is_device_removed()
        {
            log::warn!("D3D11 compositor detected GPU device removal; recreating device");
            self.gpu = None;
            D3dStudioDevice::invalidate_shared();
            if let Ok(studio) = D3dStudioDevice::shared()
                && let Ok(comp) = D3dCompositor::new(Arc::clone(&studio))
            {
                self.metal.adapter_name = studio.adapter_name().to_string();
                self.metal.studio = Some(studio);
                self.gpu = Some(comp);
            }
        }
    }

    pub fn set_canvas(&mut self, width: u32, height: u32) {
        let size = (width.max(16) & !1, height.max(16) & !1);
        if self.canvas != size {
            self.canvas = size;
            self.last_render = None;
        }
    }

    pub fn release_unused_pools(&mut self, program: bool, preview: bool) {
        if !program && !preview {
            self.last_render = None;
            if let Some(gpu) = &mut self.gpu {
                gpu.release_pools();
            }
        }
    }

    pub fn finish_transition(&self) {}

    pub fn share_images(&mut self, other: &Compositor) {
        for (k, v) in &other.image_cache {
            self.image_cache.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }

    pub fn clear_images(&self) {}

    pub fn retain_sources(&mut self, keep: &HashMap<u64, bool>, chat: Option<Arc<ChatHighlight>>) {
        self.chat_highlight = chat;
        self.text_cache.retain(|(id, _, _, _), _| keep.get(id).copied().unwrap_or(false));
    }

    pub fn set_twitch_alert(&mut self, alert: Option<Arc<TwitchAlert>>) {
        self.twitch_alert = alert;
    }

    pub fn shows_twitch_alert(&self) -> bool {
        self.twitch_alert.is_some()
    }

    pub fn take_twitch_layers(&mut self) -> Option<TwitchLayers> {
        self.twitch_layers.take()
    }

    pub fn take_sizes_changed(&mut self) -> bool {
        std::mem::take(&mut self.sizes_changed)
    }

    #[cfg(test)]
    pub fn compose(&mut self, scene: &Scene, frame_for: impl FnMut(usize) -> Option<SourceFrame>) -> Vec<Layer> {
        self.compose_at(scene, crate::config::now_ms(), frame_for)
    }

    pub fn compose_at(
        &mut self,
        scene: &Scene,
        now_ms: u64,
        mut frame_for: impl FnMut(usize) -> Option<SourceFrame>,
    ) -> Vec<Layer> {
        self.chat_rect = None;
        self.twitch_layers = None;
        let mut layers = Vec::with_capacity(scene.sources.len());

        for (index, source) in scene.sources.iter().enumerate() {
            if !source.visible || source.w < 1.0 || source.h < 1.0 || source.opacity <= 0.001 {
                continue;
            }
            match &source.kind {
                SourceKind::Color { rgb } => {
                    layers.push(Layer {
                        content: LayerContent::Color(*rgb),
                        x: source.x,
                        y: source.y,
                        w: source.w,
                        h: source.h,
                        opacity: source.opacity,
                        region: FULL_REGION,
                        rotation_deg: source.effects.rotation_deg,
                        flip_h: source.effects.flip_h,
                        flip_v: source.effects.flip_v,
                        shape: shape_for(source, source.w, source.h),
                        filters: filters_from_effects(&source.effects),
                    });
                }
                SourceKind::Image { path } => {
                    let buf = self.load_image(path);
                    if let Some(buf) = buf {
                        push_fitted(&mut layers, source, buf);
                    }
                }
                SourceKind::Text { text, size, rgb } => {
                    let key = (source.id, text.clone(), (*size * 10.0) as u32, *rgb);
                    let buf = self
                        .text_cache
                        .entry(key)
                        .or_insert_with(|| platform::cg::render_text_bgra(text, "Segoe UI", *size, true, *rgb, None))
                        .clone();
                    if let Some(buf) = buf {
                        push_fitted(&mut layers, source, buf);
                    }
                }
                SourceKind::Countdown(countdown) => {
                    let label = countdown.display_text(now_ms);
                    let font = countdown_font_name(countdown.style.font);
                    let bold = matches!(countdown.style.weight, CountdownWeight::Bold | CountdownWeight::Black | CountdownWeight::Semibold);
                    let size = countdown.style.size.max(16.0);
                    let key = (source.id, format!("cd:{label}:{font}:{bold}"), (size * 10.0) as u32, countdown.style.rgb);
                    let buf = self
                        .text_cache
                        .entry(key)
                        .or_insert_with(|| render_countdown_card(&label, font, size, bold, countdown))
                        .clone();
                    if let Some(buf) = buf {
                        self.note_size(source.id, (buf.width() as f32, buf.height() as f32));
                        push_fitted(&mut layers, source, buf);
                    }
                }
                SourceKind::Chat(style) => {
                    if let Some(chat) = self.chat_highlight.clone()
                        && let Some(buf) = render_chat_card(&chat, style, source.w.max(240.0) as u32)
                    {
                        let (bw, bh) = (buf.width() as f32, buf.height() as f32);
                        let ((x, y, w, h), _) = contain((source.x, source.y, source.w, source.h), (bw, bh));
                        self.chat_rect = Some((x, y, w, h));
                        layers.push(Layer {
                            content: LayerContent::Frame(buf),
                            x,
                            y,
                            w,
                            h,
                            opacity: source.opacity,
                            region: FULL_REGION,
                            rotation_deg: 0.0,
                            flip_h: false,
                            flip_v: false,
                            shape: None,
                            filters: GpuLayerFilters::default(),
                        });
                    }
                }
                SourceKind::ChatFeed(style) => {
                    self.note_size(source.id, (source.w, source.h));
                    if let Some(buf) = render_chat_feed(&self.feed_messages, style, source.w as u32, source.h as u32) {
                        layers.push(Layer {
                            content: LayerContent::Frame(buf),
                            x: source.x,
                            y: source.y,
                            w: source.w,
                            h: source.h,
                            opacity: source.opacity,
                            region: FULL_REGION,
                            rotation_deg: 0.0,
                            flip_h: false,
                            flip_v: false,
                            shape: None,
                            filters: GpuLayerFilters::default(),
                        });
                    }
                }
                SourceKind::TwitchAlerts(style) => {
                    if let Some(alert) = self.twitch_alert.clone()
                        && let Some(buf) = render_twitch_alert(&alert, style, source.w.max(280.0) as u32)
                    {
                        let (bw, bh) = (buf.width() as f32, buf.height() as f32);
                        let ((x, y, w, h), _) = contain((source.x, source.y, source.w, source.h), (bw, bh));
                        let layer = Layer {
                            content: LayerContent::Frame(buf),
                            x,
                            y,
                            w,
                            h,
                            opacity: source.opacity,
                            region: FULL_REGION,
                            rotation_deg: 0.0,
                            flip_h: false,
                            flip_v: false,
                            shape: None,
                            filters: GpuLayerFilters::default(),
                        };
                        self.twitch_layers = Some(TwitchLayers { layers: vec![layer], preview_only: alert.test });
                    }
                }
                SourceKind::Display { .. }
                | SourceKind::Window { .. }
                | SourceKind::Game { .. }
                | SourceKind::Camera { .. }
                | SourceKind::Video { .. }
                | SourceKind::Browser(_) => {
                    if let Some(sf) = frame_for(index) {
                        self.note_size(source.id, (sf.frame.width() as f32, sf.frame.height() as f32));
                        push_fitted(&mut layers, source, sf.frame);
                    }
                }
            }
        }
        layers
    }

    fn note_size(&mut self, id: u64, size: (f32, f32)) {
        if self.native_sizes.get(&id).copied() != Some(size) {
            self.native_sizes.insert(id, size);
            self.sizes_changed = true;
        }
    }

    fn load_image(&mut self, path: &str) -> Option<PixelBuffer> {
        if path.is_empty() {
            return None;
        }
        if let Some(cached) = self.image_cache.get(path) {
            return cached.clone();
        }
        let decoded = decode_image_file(path);
        self.image_cache.insert(path.to_string(), decoded.clone());
        decoded
    }

    pub fn waiting_for_images(&self) -> bool {
        false
    }

    pub fn has_fresh_images(&self) -> bool {
        false
    }

    pub fn set_clock(&mut self, tick: Instant) {
        self.clock = tick;
    }

    pub fn animating(&self) -> bool {
        false
    }

    pub fn update_feeds(&mut self, messages: &Arc<Vec<ChatMessage>>, live: bool) -> bool {
        let changed = !Arc::ptr_eq(&self.feed_messages, messages) || self.feed_live != live;
        self.feed_messages = messages.clone();
        self.feed_live = live;
        changed
    }

    pub fn needs_chat_settle(&self) -> bool {
        false
    }

    pub fn render(&mut self, layers: &[Layer], target: Target) -> Option<PixelBuffer> {
        self.render_frame(layers, target, None).map(|(frame, _)| frame)
    }

    pub fn render_frame(
        &mut self,
        layers: &[Layer],
        target: Target,
        preview_size: Option<(u32, u32)>,
    ) -> Option<(PixelBuffer, Option<PixelBuffer>)> {
        let pending = self.submit_frame(layers, target, preview_size)?;
        self.complete_render(pending)
    }

    pub fn submit_frame(
        &mut self,
        layers: &[Layer],
        target: Target,
        preview_size: Option<(u32, u32)>,
    ) -> Option<PendingRender> {
        let (dw, dh) = match target {
            Target::Program => self.canvas,
            Target::Preview(pw, ph) => (pw.max(16) & !1, ph.max(16) & !1),
        };
        let norm_preview = preview_size.map(|(pw, ph)| ((pw.max(16) & !1).min(dw), (ph.max(16) & !1).min(dh)));
        let keys = layer_keys(layers);
        if let Some((prev_keys, prev_size, prev_pv_size, prev_buf, prev_pv)) = &self.last_render
            && *prev_size == (dw, dh)
            && *prev_keys == keys
        {
            // A preview resize must not invalidate the encoder's unchanged-frame cache.
            if *prev_pv_size == norm_preview {
                return Some(PendingRender { buffer: prev_buf.clone(), preview: prev_pv.clone() });
            }
            let buffer = prev_buf.clone();
            let preview = norm_preview.and_then(|(pw, ph)| self.render_preview_from_output(&buffer, pw, ph));
            self.last_render = Some((keys, (dw, dh), norm_preview, buffer.clone(), preview.clone()));
            return Some(PendingRender { buffer, preview });
        }
        // A cache miss invalidates the old entry. Let the texture pool reuse
        // its surface before rendering, unless another consumer still owns it.
        self.last_render = None;
        self.recover_gpu_if_removed();
        if self.gpu.is_some() {
            let gpu_layers = to_gpu_layers(layers);
            let canvas = self.canvas;
            let result = if let Some(gpu) = &mut self.gpu {
                match target {
                    Target::Program => gpu.render_program(&gpu_layers, canvas, (dw, dh), norm_preview),
                    Target::Preview(..) => gpu.render_preview_only(&gpu_layers, canvas, (dw, dh)).map(|b| (b, None)),
                }
            } else {
                unreachable!()
            };
            match result {
                Ok((buffer, preview)) => {
                    // Don't retain a strong clone of `preview` so the UI can take ownership
                    // with zero extra full-frame copy via `Arc::try_unwrap`.
                    self.last_render = Some((keys, (dw, dh), None, buffer.clone(), None));
                    return Some(PendingRender { buffer, preview });
                }
                Err(err) => {
                    log::warn!("D3D11 render failed; falling back to CPU rasterizer: {err:#}");
                    self.gpu = None;
                }
            }
        }

        let buffer = deferred_program(layers, target, self.canvas)
            .or_else(|| rasterize_layers(layers, self.canvas, (dw, dh)))?;
        let preview = norm_preview.and_then(|(pw, ph)| {
            if pw == dw && ph == dh {
                Some(buffer.clone())
            } else if buffer.is_layered() {
                rasterize_layers(layers, self.canvas, (pw, ph))
            } else {
                scale_bgra(&buffer, pw as usize, ph as usize)
            }
        });
        self.last_render = Some((keys, (dw, dh), norm_preview, buffer.clone(), preview.clone()));
        Some(PendingRender { buffer, preview })
    }

    #[cfg(test)]
    #[allow(dead_code)]
    pub fn render_transition(
        &mut self,
        first: &[Layer],
        second: Option<&[Layer]>,
        opacity: f32,
        kind: TransitionKind,
        target: Target,
        preview_size: Option<(u32, u32)>,
    ) -> Option<(PixelBuffer, Option<PixelBuffer>)> {
        let pending = self.submit_transition(first, second, opacity, kind, target, preview_size)?;
        self.complete_render(pending)
    }

    pub fn submit_transition(
        &mut self,
        first: &[Layer],
        second: Option<&[Layer]>,
        opacity: f32,
        kind: TransitionKind,
        target: Target,
        preview_size: Option<(u32, u32)>,
    ) -> Option<PendingRender> {
        let (dw, dh) = match target {
            Target::Program => self.canvas,
            Target::Preview(pw, ph) => (pw.max(16) & !1, ph.max(16) & !1),
        };
        let norm_preview = preview_size.map(|(pw, ph)| ((pw.max(16) & !1).min(dw), (ph.max(16) & !1).min(dh)));
        self.recover_gpu_if_removed();
        if self.gpu.is_some() {
            let first_gpu = to_gpu_layers(first);
            let second_gpu = second.map(to_gpu_layers);
            let gpu_kind = if second.is_none() {
                GpuTransitionKind::FadeToBlack
            } else {
                match kind {
                    TransitionKind::SwipeLeft => GpuTransitionKind::SwipeLeft,
                    TransitionKind::SwipeRight => GpuTransitionKind::SwipeRight,
                    TransitionKind::SlideLeft => GpuTransitionKind::SlideLeft,
                    TransitionKind::SlideRight => GpuTransitionKind::SlideRight,
                    TransitionKind::LumaWipe => GpuTransitionKind::LumaWipe,
                    TransitionKind::FadeToBlack => GpuTransitionKind::FadeToBlack,
                    TransitionKind::Fade | TransitionKind::Cut => GpuTransitionKind::Fade,
                }
            };
            let cpu_only = matches!(target, Target::Preview(..));
            let res = self.gpu.as_mut().unwrap().render_transition(
                &first_gpu,
                second_gpu.as_deref(),
                opacity.clamp(0.0, 1.0),
                gpu_kind,
                self.canvas,
                (dw, dh),
                norm_preview,
                cpu_only,
            );
            match res {
                Ok((buffer, preview)) => return Some(PendingRender { buffer, preview }),
                Err(err) => {
                    log::warn!("D3D11 transition failed; falling back to CPU: {err:#}");
                    self.gpu = None;
                }
            }
        }
        let a = rasterize_layers(first, self.canvas, (dw, dh))?;
        let buffer = if let Some(second_layers) = second {
            let b = rasterize_layers(second_layers, self.canvas, (dw, dh))?;
            transition_buffers(&a, &b, opacity.clamp(0.0, 1.0), kind)?
        } else {
            scale_opacity(&a, opacity.clamp(0.0, 1.0))?
        };
        let preview = norm_preview.and_then(|(pw, ph)| scale_bgra(&buffer, pw as usize, ph as usize));
        Some(PendingRender { buffer, preview })
    }

    pub fn complete_render(&mut self, pending: PendingRender) -> Option<(PixelBuffer, Option<PixelBuffer>)> {
        Some((pending.buffer, pending.preview))
    }

    pub fn full_layer(&self, frame: PixelBuffer, opacity: f32) -> Layer {
        Layer {
            content: LayerContent::Frame(frame),
            x: 0.0,
            y: 0.0,
            w: self.canvas.0 as f32,
            h: self.canvas.1 as f32,
            opacity,
            region: FULL_REGION,
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            shape: None,
            filters: GpuLayerFilters::default(),
        }
    }

    pub fn render_preview_from_output(&mut self, output: &PixelBuffer, pw: u32, ph: u32) -> Option<PixelBuffer> {
        let pw = pw.max(16) & !1;
        let ph = ph.max(16) & !1;
        if let Some(gpu) = &mut self.gpu
            && let Ok(prev) = gpu.downscale_to_cpu_preview(output, pw, ph)
        {
            return Some(prev);
        }
        let (pw, ph) = (pw as usize, ph as usize);
        if output.width() == pw && output.height() == ph && !output.is_gpu() {
            return Some(output.clone());
        }
        scale_bgra(output, pw, ph)
    }
}

pub fn image_size(path: &str) -> Option<(f32, f32)> {
    let (w, h) = image::image_dimensions(Path::new(path)).ok()?;
    (w > 0 && h > 0).then_some((w as f32, h as f32))
}

#[allow(dead_code)]
pub fn chat_size(chat: &ChatHighlight, style: &ChatOverlayStyle, max_width: f32) -> Option<(f32, f32)> {
    let buf = render_chat_card(chat, style, max_width.max(240.0) as u32)?;
    Some((buf.width() as f32, buf.height() as f32))
}

pub fn countdown_size(countdown: &Countdown) -> Option<(f32, f32)> {
    let font = countdown_font_name(countdown.style.font);
    let bold = matches!(
        countdown.style.weight,
        CountdownWeight::Bold | CountdownWeight::Black | CountdownWeight::Semibold
    );
    let mut best = (0.0f32, 0.0f32);
    for label in countdown.layout_texts() {
        if let Some(buf) = render_countdown_card(&label, font, countdown.style.size.max(16.0), bold, countdown) {
            best.0 = best.0.max(buf.width() as f32);
            best.1 = best.1.max(buf.height() as f32);
        }
    }
    (best.0 > 0.0 && best.1 > 0.0).then_some(best)
}

fn countdown_font_name(font: CountdownFont) -> &'static str {
    match font {
        CountdownFont::System => "Segoe UI",
        CountdownFont::Mono => "Consolas",
        CountdownFont::Rounded => "Segoe UI",
        CountdownFont::Serif => "Georgia",
    }
}

fn shape_for(source: &Source, w: f32, h: f32) -> Option<Shape> {
    let radius = match source.effects.mask {
        Mask::None => 0.0,
        Mask::Rounded => source.effects.radius.min(w.min(h) * 0.5),
        Mask::Circle => w.min(h) * 0.5,
    };
    if radius <= 0.0 && source.effects.border_width <= 0.0 && !source.effects.shadow {
        return None;
    }
    Some(Shape {
        radius,
        border: source.effects.border_width,
        border_rgb: source.effects.border_rgb,
        shadow: source.effects.shadow,
    })
}

fn push_fitted(layers: &mut Vec<Layer>, source: &Source, buf: PixelBuffer) {
    let native = (buf.width() as f32, buf.height() as f32);
    let region = source.crop.uv(native);
    let vis = source.crop.visible(native);
    let ((x, y, w, h), _) = contain((source.x, source.y, source.w, source.h), vis);
    layers.push(Layer {
        content: LayerContent::Frame(buf),
        x,
        y,
        w,
        h,
        opacity: source.opacity,
        region,
        rotation_deg: source.effects.rotation_deg,
        flip_h: source.effects.flip_h,
        flip_v: source.effects.flip_v,
        shape: shape_for(source, w, h),
        filters: filters_from_effects(&source.effects),
    });
}

fn decode_image_file(path: &str) -> Option<PixelBuffer> {
    let img = image::open(Path::new(path)).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let mut bgra = img.into_raw();
    for px in bgra.chunks_exact_mut(4) {
        px.swap(0, 2); // RGBA -> BGRA
    }
    PixelBuffer::new_bgra(w as usize, h as usize, bgra)
}

fn render_countdown_card(label: &str, font: &str, size: f32, bold: bool, cd: &Countdown) -> Option<PixelBuffer> {
    let txt = platform::cg::render_text_bgra(label, font, size, bold, cd.style.rgb, None)?;
    if !cd.style.background {
        return Some(txt);
    }
    let pad = cd.style.bg_padding.clamp(4.0, 128.0).round() as usize;
    let w = txt.width() + pad * 2;
    let h = txt.height() + (pad * 2 / 3) * 2;
    let mut bg = vec![0u8; w * h * 4];
    let bg_rgb = cd.style.bg_rgb;
    let (br, bgc, bb) = (((bg_rgb >> 16) & 0xFF) as u8, ((bg_rgb >> 8) & 0xFF) as u8, (bg_rgb & 0xFF) as u8);
    let alpha = (cd.style.bg_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    let rad = cd.style.bg_radius.min((h as f32) * 0.5);
    fill_rounded_rect(&mut bg, w, h, bb, bgc, br, alpha, rad);
    blit_over(&mut bg, w, h, &txt, pad, pad * 2 / 3);
    PixelBuffer::new_bgra(w, h, bg)
}

fn render_chat_card(chat: &ChatHighlight, style: &ChatOverlayStyle, max_width: u32) -> Option<PixelBuffer> {
    let font_size = style.size.clamp(16.0, 64.0);
    let pad = (font_size * 0.65).round() as usize;
    let text_w = (max_width as usize).saturating_sub(pad * 2).max(160) as u32;
    let header = platform::cg::render_text_bgra(&chat.name, "Segoe UI", font_size * 0.85, true, chat.color, Some(text_w))?;
    let body = platform::cg::render_text_bgra(&chat.text, "Segoe UI", font_size, false, 0xF4F5F8, Some(text_w))?;
    let gap = (font_size * 0.25).round() as usize;
    let w = header.width().max(body.width()) + pad * 2;
    let h = header.height() + gap + body.height() + pad * 2;
    let mut bg = vec![0u8; w * h * 4];
    fill_rounded_rect(&mut bg, w, h, 24, 18, 16, 225, 16.0);
    blit_over(&mut bg, w, h, &header, pad, pad);
    blit_over(&mut bg, w, h, &body, pad, pad + header.height() + gap);
    PixelBuffer::new_bgra(w, h, bg)
}

fn render_chat_feed(messages: &[ChatMessage], style: &ChatFeed, w: u32, h: u32) -> Option<PixelBuffer> {
    let (w, h) = (w.clamp(64, 3840) as usize, h.clamp(64, 2160) as usize);
    let mut bg = vec![0u8; w * h * 4];
    let font_size = style.size.clamp(14.0, 48.0);
    let pad = 16usize;
    let max_w = w.saturating_sub(pad * 2).max(80) as u32;
    let mut y = h.saturating_sub(pad);

    let recent: Vec<String> = if messages.is_empty() {
        vec!["Phoenix Live: Chat overlay ready".to_string()]
    } else {
        messages
            .iter()
            .rev()
            .filter(|m| style.platforms.includes(m.platform))
            .take(12)
            .map(|m| format!("{}: {}", m.content.name, m.content.text))
            .collect()
    };

    for line in recent {
        let Some(rendered) = platform::cg::render_text_bgra(&line, countdown_font_name(style.font), font_size, false, style.rgb, Some(max_w)) else {
            continue;
        };
        let card_h = rendered.height() + 12;
        if y < card_h + pad {
            break;
        }
        y -= card_h;
        let card_w = (rendered.width() + 20).min(w - pad * 2);
        let mut card = vec![0u8; card_w * card_h * 4];
        let (br, bgc, bb) = (((style.bg_rgb >> 16) & 0xFF) as u8, ((style.bg_rgb >> 8) & 0xFF) as u8, (style.bg_rgb & 0xFF) as u8);
        let alpha = (style.bg_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        fill_rounded_rect(&mut card, card_w, card_h, bb, bgc, br, alpha, style.bg_radius);
        blit_over(&mut card, card_w, card_h, &rendered, 10, 6);
        if let Some(cbuf) = PixelBuffer::new_bgra(card_w, card_h, card) {
            blit_over(&mut bg, w, h, &cbuf, pad, y);
        }
        y = y.saturating_sub(style.gap.max(4.0) as usize);
    }
    PixelBuffer::new_bgra(w, h, bg)
}

fn render_twitch_alert(alert: &TwitchAlert, style: &TwitchAlertStyle, max_width: u32) -> Option<PixelBuffer> {
    let title = match alert.event {
        TwitchAlertEvent::Subscription | TwitchAlertEvent::Resubscription | TwitchAlertEvent::Gift => {
            if alert.title.is_empty() { alert.name.clone() } else { format!("{} — {}", alert.name, alert.title) }
        }
    };
    let pad = 20usize;
    let text_w = (max_width as usize).saturating_sub(pad * 2).max(180) as u32;
    let rendered = platform::cg::render_text_bgra(&title, countdown_font_name(style.font), style.size.clamp(18.0, 64.0), true, style.rgb, Some(text_w))?;
    let w = rendered.width() + pad * 2;
    let h = rendered.height() + pad * 2;
    let mut bg = vec![0u8; w * h * 4];
    let (br, bgc, bb) = (((style.bg_rgb >> 16) & 0xFF) as u8, ((style.bg_rgb >> 8) & 0xFF) as u8, (style.bg_rgb & 0xFF) as u8);
    let alpha = (style.bg_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    fill_rounded_rect(&mut bg, w, h, bb, bgc, br, alpha, 16.0);
    blit_over(&mut bg, w, h, &rendered, pad, pad);
    PixelBuffer::new_bgra(w, h, bg)
}

fn fill_rounded_rect(dst: &mut [u8], w: usize, h: usize, b: u8, g: u8, r: u8, a: u8, radius: f32) {
    let rad = radius.min(w as f32 * 0.5).min(h as f32 * 0.5);
    let r2 = rad * rad;
    for y in 0..h {
        let dy = if (y as f32) < rad {
            rad - y as f32
        } else if (y as f32) > h as f32 - 1.0 - rad {
            y as f32 - (h as f32 - 1.0 - rad)
        } else {
            0.0
        };
        let row = y * w * 4;
        for x in 0..w {
            let dx = if (x as f32) < rad {
                rad - x as f32
            } else if (x as f32) > w as f32 - 1.0 - rad {
                x as f32 - (w as f32 - 1.0 - rad)
            } else {
                0.0
            };
            if dx == 0.0 || dy == 0.0 || dx * dx + dy * dy <= r2 {
                let i = row + x * 4;
                dst[i] = b;
                dst[i + 1] = g;
                dst[i + 2] = r;
                dst[i + 3] = a;
            }
        }
    }
}

fn blit_over(dst: &mut [u8], dw: usize, dh: usize, src: &PixelBuffer, ox: usize, oy: usize) {
    let sw = src.width();
    let sh = src.height();
    let sdata = src.bgra();
    let sstride = src.stride();
    for y in 0..sh {
        let dy = oy + y;
        if dy >= dh {
            break;
        }
        for x in 0..sw {
            let dx = ox + x;
            if dx >= dw {
                break;
            }
            let si = y * sstride + x * 4;
            let sa = sdata[si + 3] as u32;
            if sa == 0 {
                continue;
            }
            let di = (dy * dw + dx) * 4;
            if sa == 255 {
                dst[di..di + 4].copy_from_slice(&sdata[si..si + 4]);
            } else {
                let inv = 255 - sa;
                dst[di] = ((sdata[si] as u32 * sa + dst[di] as u32 * inv + 127) / 255) as u8;
                dst[di + 1] = ((sdata[si + 1] as u32 * sa + dst[di + 1] as u32 * inv + 127) / 255) as u8;
                dst[di + 2] = ((sdata[si + 2] as u32 * sa + dst[di + 2] as u32 * inv + 127) / 255) as u8;
                dst[di + 3] = (sa + (dst[di + 3] as u32 * inv + 127) / 255).min(255) as u8;
            }
        }
    }
}

fn deferred_program(layers: &[Layer], target: Target, canvas: (u32, u32)) -> Option<PixelBuffer> {
    if target != Target::Program || layers.len() < 2 || !gpu_acceleration_enabled() {
        return None;
    }
    let mut rects = Vec::with_capacity(layers.len());
    for layer in layers {
        let LayerContent::Frame(frame) = &layer.content else { return None };
        if layer.opacity != 1.0 || layer.region != FULL_REGION || layer.shape.is_some()
            || layer.x < 0.0 || layer.y < 0.0 || layer.x.fract() != 0.0 || layer.y.fract() != 0.0
            || layer.w != frame.width() as f32 || layer.h != frame.height() as f32 {
            return None;
        }
        rects.push((frame.clone(), layer.x as usize, layer.y as usize));
    }
    let buffer = PixelBuffer::opaque_layers(rects)?;
    ((buffer.width(), buffer.height()) == (canvas.0 as usize, canvas.1 as usize)).then_some(buffer)
}

fn rasterize_layers(layers: &[Layer], canvas: (u32, u32), out_size: (u32, u32)) -> Option<PixelBuffer> {
    let (ow, oh) = (out_size.0 as usize, out_size.1 as usize);
    let sx = ow as f32 / canvas.0.max(1) as f32;
    let sy = oh as f32 / canvas.1.max(1) as f32;

    // Fast path: when layer 0 is an opaque full-frame 1:1 buffer (e.g. Display capture at canvas size),
    // skip zero-fill + opaque-black fill + per-pixel alpha check and memcpy it straight in!
    let mut start_ix = 0usize;
    let mut dst = if let Some(first) = layers.first()
        && let LayerContent::Frame(frame) = &first.content
        && frame.is_opaque()
        && first.opacity >= 0.999
        && first.shape.is_none()
        && first.region == FULL_REGION
        && (first.x * sx).round() as i32 == 0
        && (first.y * sy).round() as i32 == 0
        && (first.w * sx).round() as usize == ow
        && (first.h * sy).round() as usize == oh
        && frame.width() == ow
        && frame.height() == oh
        && frame.stride() == ow * 4
    {
        if layers.len() == 1 {
            return Some(frame.clone());
        }
        start_ix = 1;
        frame.bgra()[..ow * oh * 4].to_vec()
    } else {
        let mut buf = vec![0u8; ow * oh * 4];
        // Opaque black background (u32 fill auto-vectorizes cleanly).
        for px in buf.chunks_exact_mut(4) {
            px[3] = 255;
        }
        buf
    };

    for layer in &layers[start_ix..] {
        let lx0 = (layer.x * sx).round() as i32;
        let ly0 = (layer.y * sy).round() as i32;
        let lw = (layer.w * sx).round() as i32;
        let lh = (layer.h * sy).round() as i32;
        if lw <= 0 || lh <= 0 {
            continue;
        }
        let x0 = lx0.max(0) as usize;
        let y0 = ly0.max(0) as usize;
        let x1 = (lx0 + lw).min(ow as i32).max(0) as usize;
        let y1 = (ly0 + lh).min(oh as i32).max(0) as usize;
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        let opacity = (layer.opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
        if opacity == 0 {
            continue;
        }

        let rad = layer.shape.map(|s| s.radius * sx.min(sy)).unwrap_or(0.0);
        let border = layer.shape.map(|s| s.border * sx.min(sy)).unwrap_or(0.0);
        let brgb = layer.shape.map(|s| s.border_rgb).unwrap_or(0);
        let (br, bg, bb) = (((brgb >> 16) & 0xFF) as u8, ((brgb >> 8) & 0xFF) as u8, (brgb & 0xFF) as u8);
        let has_shape = rad > 0.5 || border > 0.5;
        let r_outer = rad.min(lw as f32 * 0.5).min(lh as f32 * 0.5);
        let r_inner = (r_outer - border).max(0.0);

        match &layer.content {
            LayerContent::Color(rgb) => {
                let r = ((*rgb >> 16) & 0xFF) as u8;
                let g = ((*rgb >> 8) & 0xFF) as u8;
                let b = (*rgb & 0xFF) as u8;
                if !has_shape && opacity == 255 {
                    for y in y0..y1 {
                        let row = y * ow * 4;
                        for pixel in dst[row + x0 * 4..row + x1 * 4].chunks_exact_mut(4) {
                            pixel.copy_from_slice(&[b, g, r, 255]);
                        }
                    }
                    continue;
                }
                for y in y0..y1 {
                    let row = y * ow * 4;
                    for x in x0..x1 {
                        if has_shape {
                            let (inside, on_border) = shape_test(
                                (x as i32 - lx0) as f32,
                                (y as i32 - ly0) as f32,
                                lw as f32,
                                lh as f32,
                                r_outer,
                                r_inner,
                                border,
                            );
                            if !inside {
                                continue;
                            }
                            let (pb, pg, pr) = if on_border { (bb, bg, br) } else { (b, g, r) };
                            blend_pixel(&mut dst[row + x * 4..row + x * 4 + 4], pb, pg, pr, opacity);
                        } else {
                            blend_pixel(&mut dst[row + x * 4..row + x * 4 + 4], b, g, r, opacity);
                        }
                    }
                }
            }
            LayerContent::Frame(frame) => {
                let fw = frame.width();
                let fh = frame.height();
                let fstride = frame.stride();
                let fdata = frame.bgra();
                let [u0, v0, u1, v1] = layer.region;
                let src_x0 = u0 * fw as f32;
                let src_y0 = v0 * fh as f32;
                let src_w = ((u1 - u0) * fw as f32).max(1.0);
                let src_h = ((v1 - v0) * fh as f32).max(1.0);

                // Precompute x-mapping table for this layer.
                let mut x_map = Vec::with_capacity(x1 - x0);
                for x in x0..x1 {
                    let fx = (x as i32 - lx0) as f32 / lw as f32;
                    let sx_px = ((src_x0 + fx * src_w) as usize).min(fw - 1);
                    x_map.push(sx_px * 4);
                }

                for y in y0..y1 {
                    let fy = (y as i32 - ly0) as f32 / lh as f32;
                    let sy_px = ((src_y0 + fy * src_h) as usize).min(fh - 1);
                    let srow = &fdata[sy_px * fstride..sy_px * fstride + fw * 4];
                    let drow = &mut dst[y * ow * 4..(y + 1) * ow * 4];

                    if !has_shape && opacity == 255 && frame.is_opaque() {
                        let pixels = drow[x0 * 4..x1 * 4].chunks_exact_mut(4);
                        for (pixel, &offset) in pixels.zip(&x_map) {
                            pixel.copy_from_slice(&srow[offset..offset + 4]);
                        }
                    } else if !has_shape && opacity == 255 {
                        for (i, &soff) in x_map.iter().enumerate() {
                            let dx = (x0 + i) * 4;
                            let sa = srow[soff + 3] as u32;
                            if sa == 255 {
                                drow[dx..dx + 4].copy_from_slice(&srow[soff..soff + 4]);
                            } else if sa > 0 {
                                blend_pixel(&mut drow[dx..dx + 4], srow[soff], srow[soff + 1], srow[soff + 2], sa);
                            }
                        }
                    } else {
                        for (i, &soff) in x_map.iter().enumerate() {
                            let x = x0 + i;
                            let dx = x * 4;
                            if has_shape {
                                let (inside, on_border) = shape_test(
                                    (x as i32 - lx0) as f32,
                                    (y as i32 - ly0) as f32,
                                    lw as f32,
                                    lh as f32,
                                    r_outer,
                                    r_inner,
                                    border,
                                );
                                if !inside {
                                    continue;
                                }
                                if on_border {
                                    blend_pixel(&mut drow[dx..dx + 4], bb, bg, br, opacity);
                                    continue;
                                }
                            }
                            let sa = (srow[soff + 3] as u32 * opacity + 127) / 255;
                            if sa > 0 {
                                blend_pixel(&mut drow[dx..dx + 4], srow[soff], srow[soff + 1], srow[soff + 2], sa);
                            }
                        }
                    }
                }
            }
        }
    }

    PixelBuffer::new_bgra(ow, oh, dst)
}

#[inline(always)]
fn shape_test(px: f32, py: f32, w: f32, h: f32, r_outer: f32, r_inner: f32, border: f32) -> (bool, bool) {
    let dx = (r_outer - px).max(px - (w - 1.0 - r_outer)).max(0.0);
    let dy = (r_outer - py).max(py - (h - 1.0 - r_outer)).max(0.0);
    let dist_sq = dx * dx + dy * dy;
    if r_outer > 0.0 && dist_sq > r_outer * r_outer {
        return (false, false);
    }
    if border <= 0.5 {
        return (true, false);
    }
    if px < border || py < border || px >= w - border || py >= h - border {
        return (true, true);
    }
    if r_inner > 0.0 {
        let ix = (r_inner - (px - border)).max((px - border) - (w - 2.0 * border - 1.0 - r_inner)).max(0.0);
        let iy = (r_inner - (py - border)).max((py - border) - (h - 2.0 * border - 1.0 - r_inner)).max(0.0);
        if ix * ix + iy * iy > r_inner * r_inner {
            return (true, true);
        }
    }
    (true, false)
}

#[inline(always)]
fn blend_pixel(dst: &mut [u8], b: u8, g: u8, r: u8, a: u32) {
    if a >= 255 {
        dst[0] = b;
        dst[1] = g;
        dst[2] = r;
        dst[3] = 255;
    } else {
        let inv = 255 - a;
        dst[0] = ((b as u32 * a + dst[0] as u32 * inv + 127) / 255) as u8;
        dst[1] = ((g as u32 * a + dst[1] as u32 * inv + 127) / 255) as u8;
        dst[2] = ((r as u32 * a + dst[2] as u32 * inv + 127) / 255) as u8;
        dst[3] = 255;
    }
}

fn scale_bgra(src: &PixelBuffer, dw: usize, dh: usize) -> Option<PixelBuffer> {
    let sw = src.width();
    let sh = src.height();
    let sdata = src.bgra();
    let sstride = src.stride();
    let mut dst = vec![0u8; dw * dh * 4];
    let x_map: Vec<usize> = (0..dw).map(|x| ((x * sw) / dw).min(sw - 1) * 4).collect();
    for y in 0..dh {
        let sy = ((y * sh) / dh).min(sh - 1);
        let srow = &sdata[sy * sstride..sy * sstride + sw * 4];
        let drow = &mut dst[y * dw * 4..(y + 1) * dw * 4];
        for (x, &soff) in x_map.iter().enumerate() {
            let dx = x * 4;
            drow[dx..dx + 4].copy_from_slice(&srow[soff..soff + 4]);
        }
    }
    PixelBuffer::new_bgra(dw, dh, dst)
}

/// Match the directional and luma transitions when the hardware compositor is unavailable.
fn transition_buffers(a: &PixelBuffer, b: &PixelBuffer, t: f32, kind: TransitionKind) -> Option<PixelBuffer> {
    use TransitionKind::*;
    if t <= 0.0 { return Some(a.clone()); }
    if t >= 1.0 { return Some(b.clone()); }
    if !matches!(kind, SlideLeft | SlideRight | SwipeLeft | SwipeRight | LumaWipe) {
        return blend_buffers(a, b, t);
    }
    let (w, h) = (a.width(), a.height());
    if (w, h) != (b.width(), b.height()) { return None; }
    let (ad, bd) = (a.bgra(), b.bgra());
    let pitch = w * 4;
    let mut out = vec![0; pitch * h];
    let shift = (t * w as f32).round() as usize * 4;
    let edge = t * 1.08 - 0.04;
    let weight = |coord: f32| {
        let u = ((edge + 0.04 - coord) / 0.08).clamp(0.0, 1.0);
        (u * u * (3.0 - 2.0 * u) * 255.0).round() as u32
    };
    let weights: Vec<_> = (0..w).map(|x| {
        let u = (x as f32 + 0.5) / w as f32;
        weight(if kind == SwipeLeft { 1.0 - u } else { u })
    }).collect();
    for (y, dst) in out.chunks_exact_mut(pitch).enumerate() {
        let ar = ad.get(y * a.stride()..y * a.stride() + pitch)?;
        let br = bd.get(y * b.stride()..y * b.stride() + pitch)?;
        match kind {
            SlideLeft => {
                dst[..pitch-shift].copy_from_slice(&ar[shift..]);
                dst[pitch-shift..].copy_from_slice(&br[..shift]);
            }
            SlideRight => {
                dst[..shift].copy_from_slice(&br[pitch-shift..]);
                dst[shift..].copy_from_slice(&ar[..pitch-shift]);
            }
            _ => for (x, px) in dst.chunks_exact_mut(4).enumerate() {
                let i = x * 4;
                let alpha = if kind == LumaWipe {
                    weight((ar[i] as f32 * 0.0722 + ar[i+1] as f32 * 0.7152 + ar[i+2] as f32 * 0.2126) / 255.0)
                } else { weights[x] };
                for c in 0..3 {
                    px[c] = ((ar[i+c] as u32 * (255-alpha) + br[i+c] as u32 * alpha + 127) / 255) as u8;
                }
                px[3] = 255;
            },
        }
    }
    PixelBuffer::new_bgra(w, h, out)
}

#[test]
fn software_transitions_preserve_direction_and_endpoints() {
    use TransitionKind::*;
    let a = PixelBuffer::solid(32, 16, 0).unwrap();
    let b = PixelBuffer::solid(32, 16, 0xffffff).unwrap();
    for kind in [SlideLeft, SlideRight, SwipeLeft, SwipeRight, LumaWipe] {
        assert_eq!(transition_buffers(&a, &b, 0.0, kind).unwrap(), a);
        assert_eq!(transition_buffers(&a, &b, 1.0, kind).unwrap(), b);
        let frame = transition_buffers(&a, &b, 0.5, kind).unwrap();
        let ends = (frame.bgra()[0], frame.bgra()[31 * 4]);
        match kind {
            SlideLeft | SwipeLeft => assert_eq!(ends, (0, 255)),
            LumaWipe => assert_eq!(ends, (255, 255)),
            _ => assert_eq!(ends, (255, 0)),
        }
    }
}

fn blend_buffers(a: &PixelBuffer, b: &PixelBuffer, t: f32) -> Option<PixelBuffer> {
    let (w, h) = (a.width(), a.height());
    let ad = a.bgra();
    let bd = b.bgra();
    let len = (w * h * 4).min(ad.len()).min(bd.len());
    let alpha = (t * 255.0).round() as u32;
    let inv = 255 - alpha;
    let mut out = vec![0u8; len];
    for i in (0..len).step_by(4) {
        out[i] = ((ad[i] as u32 * inv + bd[i] as u32 * alpha + 127) / 255) as u8;
        out[i + 1] = ((ad[i + 1] as u32 * inv + bd[i + 1] as u32 * alpha + 127) / 255) as u8;
        out[i + 2] = ((ad[i + 2] as u32 * inv + bd[i + 2] as u32 * alpha + 127) / 255) as u8;
        out[i + 3] = 255;
    }
    PixelBuffer::new_bgra(w, h, out)
}

fn scale_opacity(a: &PixelBuffer, opacity: f32) -> Option<PixelBuffer> {
    let (w, h) = (a.width(), a.height());
    let ad = a.bgra();
    let len = (w * h * 4).min(ad.len());
    let alpha = (opacity * 255.0).round() as u32;
    let mut out = vec![0u8; len];
    for i in (0..len).step_by(4) {
        out[i] = ((ad[i] as u32 * alpha + 127) / 255) as u8;
        out[i + 1] = ((ad[i + 1] as u32 * alpha + 127) / 255) as u8;
        out[i + 2] = ((ad[i + 2] as u32 * alpha + 127) / 255) as u8;
        out[i + 3] = 255;
    }
    PixelBuffer::new_bgra(w, h, out)
}

#[cfg(test)]
#[test]
fn preview_resizing_preserves_program_and_canvas_changes_invalidate_it() {
    let mut compositor = Compositor::new(MetalResources { adapter_name: "test".into(), studio: None });
    compositor.set_canvas(64, 32);
    let layer = compositor.full_layer(PixelBuffer::solid(64, 32, 0x1199de).unwrap(), 1.0);
    let layers = [layer];
    let a = compositor.submit_frame(&layers, Target::Program, Some((32, 16))).unwrap();
    let b = compositor.submit_frame(&layers, Target::Program, Some((48, 24))).unwrap();
    assert!(a.buffer.ptr_eq(&b.buffer));
    assert_eq!(b.preview.unwrap().width(), 48);
    assert_eq!(&b.buffer.bgra()[..4], &[0xde, 0x99, 0x11, 255]);
    let c = compositor.submit_frame(&layers, Target::Preview(32, 16), None).unwrap();
    compositor.set_canvas(128, 64);
    let d = compositor.submit_frame(&layers, Target::Preview(32, 16), None).unwrap();
    assert!(!c.buffer.ptr_eq(&d.buffer));
    assert_eq!(&d.buffer.bgra()[124..128], &[0, 0, 0, 255]);
}

#[cfg(test)]
#[test]
fn d3d11_compositor_renders_gpu_program_and_preview_resizes() {
    let Some(res) = MetalResources::prepare() else { return };
    if res.studio.is_none() {
        return;
    }
    let mut compositor = Compositor::new(res);
    compositor.set_canvas(128, 64);
    let layer = compositor.full_layer(PixelBuffer::solid(128, 64, 0x1199de).unwrap(), 1.0);
    let layers = [layer];
    let a = compositor.submit_frame(&layers, Target::Program, Some((64, 32))).unwrap();
    assert!(a.buffer.is_gpu());
    let b = compositor.submit_frame(&layers, Target::Program, Some((96, 48))).unwrap();
    assert!(a.buffer.ptr_eq(&b.buffer));
    let pv = b.preview.unwrap();
    assert!(!pv.is_gpu());
    assert_eq!((pv.width(), pv.height()), (96, 48));
    assert!(pv.bgra()[0].abs_diff(0xde) <= 3);
    assert!(pv.bgra()[1].abs_diff(0x99) <= 3);
    assert!(pv.bgra()[2].abs_diff(0x11) <= 3);
}

#[cfg(test)]
#[test]
fn nv12_matches_reference_with_padding_and_simd_tails() {
    for width in [2, 14, 32, 34, 1920] {
        let stride = width * 4 + 7;
        let data: Vec<u8> = (0..stride * 2).map(|i| ((i * 113 + i / 7) % 256) as u8).collect();
        let frame = PixelBuffer::new_bgra_strided(width, 2, stride, data).unwrap();
        let nv12 = frame.to_nv12(width, 2);
        for x in (0..width).step_by(2) {
            let mut tile = Vec::new();
            for row in [0, stride] {
                tile.extend_from_slice(&frame.bgra()[row + 4 * x..row + 4 * x + 8]);
            }
            let expected = PixelBuffer::new_bgra(2, 2, tile).unwrap().to_nv12(2, 2);
            for plane in 0..3 {
                let i = plane * width + x;
                assert_eq!(&nv12[i..i + 2], &expected[plane * 2..plane * 2 + 2]);
            }
        }
    }
}
