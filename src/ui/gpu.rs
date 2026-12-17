//! Indicador de GPU de la barra de estado y su panel: uso de GPU, si la
//! composición y la codificación van de verdad por GPU / hardware o han caído
//! a la CPU, y qué hacer para arreglarlo.

use super::main_view::MainView;
use super::{palette, settings};
use crate::config::EncoderKind;
use crate::engine::Stats;
use crate::engine::gpu::{self, EncoderStatus, Finding, Fix, Level, Renderer, Thermal};
use crate::i18n::tr;
use gpui_kit::component::button::Button;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;

#[cfg(target_os = "macos")]
const BATTERY_SETTINGS: &str = "x-apple.systempreferences:com.apple.Battery-Settings.extension";
#[cfg(not(target_os = "macos"))]
const BATTERY_SETTINGS: &str = "ms-settings:powersleep";

fn color(level: Level, _cx: &App) -> Hsla {
    match level {
        Level::Ok => palette::ok(),
        Level::Warn => palette::warn(),
        Level::Bad => palette::live(),
    }
}

fn dot(level: Level, cx: &App) -> Div {
    div().flex_none().size(px(7.)).rounded_full().bg(color(level, cx))
}

fn findings(s: &Stats, configured: EncoderKind) -> Vec<Finding> {
    gpu::diagnose(&s.gpu, &s.encoders, configured, s.frames_lagged)
}

/// «● GPU 39 %» en la barra de estado. Al hacer clic abre el panel.
pub fn status_item(main: &Entity<MainView>, cx: &App) -> Stateful<Div> {
    let m = main.read(cx);
    let s = &m.stats;
    let found = findings(s, m.config.output.encoder);
    let level = gpu::level(&found);
    let text = match (&s.gpu.renderer, s.gpu.utilization) {
        (Renderer::Failed, _) => tr("GPU: sin aceleración", "GPU: unavailable").to_string(),
        (_, Some(u)) => trf!("GPU {u:.0} %", "GPU {u:.0}%"),
        (_, None) => "GPU".to_string(),
    };
    let d3d11_active = cfg!(target_os = "windows")
        && matches!(s.gpu.renderer, Renderer::Metal { registry_id, .. } if registry_id != 0);
    let tooltip = match found.first() {
        Some(f) => trf!("{}\nHaz clic para ver por qué y cómo arreglarlo.", "{}\nClick to see why and how to fix it.", f.title),
        None if d3d11_active => tr(
            "Composición Direct3D 11 y codificación por hardware en la GPU.\nHaz clic para ver estadísticas y detalles.",
            "Direct3D 11 compositing and hardware encoding on the GPU.\nClick for stats and details.",
        )
        .to_string(),
        None if cfg!(target_os = "windows") => tr(
            "Composición por CPU (respaldo). Haz clic para ver estadísticas y el codificador activo.",
            "Compositing on the CPU (fallback). Click for stats and the active encoder.",
        )
        .to_string(),
        None => tr(
            "Composición y codificación en la GPU.\nHaz clic para ver los detalles.",
            "Compositing and encoding on the GPU.\nClick for details.",
        )
        .to_string(),
    };
    let main = main.clone();
    h_flex()
        .id("gpu-status")
        .debug_selector(|| "gpu-status".into())
        .gap_1p5()
        .px_1()
        .rounded(cx.theme().radius)
        .cursor_pointer()
        .hover(|el| el.bg(palette::row_hover()))
        .text_color(if level == Level::Ok { cx.theme().muted_foreground } else { color(level, cx) })
        .child(dot(level, cx))
        .child(super::steady(text, "GPU 000 %"))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .on_click(move |_, window, cx| open(main.clone(), window, cx))
}

/// Cuerpo del panel. Va cacheado (la capa de diálogos se rehace con cada
/// frame del preview) y se rehace con las estadísticas, una vez por segundo.
struct GpuPanel {
    main: Entity<MainView>,
    _subs: [Subscription; 2],
}

impl Render for GpuPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panel_body(&self.main, cx)
    }
}

/// Panel con el estado de cada etapa y los avisos; sigue los datos en vivo
/// mientras está abierto.
pub fn open(main: Entity<MainView>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let ticker = main.read(cx).ticker.clone();
    let panel = cx.new(|cx| GpuPanel {
        _subs: [cx.observe(&main, |_, _, cx| cx.notify()), cx.observe(&ticker, |_, _, cx| cx.notify())],
        main,
    });
    let body = cx.new(|_| super::measured::Measured::new(panel));
    window.open_dialog(cx, move |dialog, _, cx| {
        dialog.title("GPU").w(px(560.)).child(super::measured::Measured::element(&body, cx))
    });
}

fn panel_body(main: &Entity<MainView>, cx: &App) -> Div {
    let m = main.read(cx);
    let s = &m.stats;
    let configured = m.config.output.encoder;
    let found = findings(s, configured);
    let level = gpu::level(&found);
    let theme = cx.theme();
    let summary = match level {
        Level::Ok => tr("Sin avisos", "No warnings").to_string(),
        _ if found.len() == 1 => tr("Hay 1 aviso", "1 warning").to_string(),
        _ => trf!("Hay {} avisos", "{} warnings", found.len()),
    };
    v_flex()
        .gap_4()
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .child(dot(level, cx).size(px(9.)))
                .child(div().text_color(color(level, cx)).child(summary)),
        )
        .child(stages(s, configured, cx))
        .when(!found.is_empty(), |el| {
            el.child(v_flex().gap_2().children(
                found.into_iter().enumerate().map(|(ix, f)| finding_card(ix, f, main, cx)),
            ))
        })
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(if cfg!(target_os = "macos") {
                    tr(
                        "Captura, composición, preview y codificación comparten buffers de GPU (IOSurface): el vídeo no pasa por la CPU mientras todo esté en verde.",
                        "Capture, compositing, preview and encoding share GPU buffers (IOSurface): video never goes through the CPU while everything is green.",
                    )
                } else if matches!(s.gpu.renderer, Renderer::Metal { registry_id, .. } if registry_id != 0) {
                    tr(
                        "Decodificación DXVA, composición Direct3D 11 y codificación Media Foundation comparten el mismo dispositivo DXGI en la GPU.",
                        "DXVA decoding, Direct3D 11 compositing, and Media Foundation encoding share the same DXGI GPU device.",
                    )
                } else {
                    tr(
                        "Composición en CPU (respaldo) con codificación H.264/HEVC/AAC por Media Foundation.",
                        "CPU compositing fallback with Media Foundation H.264/HEVC/AAC encoding.",
                    )
                }),
        )
}

/// Filas «etapa · valor · estado».
fn stages(s: &Stats, configured: EncoderKind, cx: &App) -> Div {
    let theme = cx.theme();
    let row = |label: &'static str, value: String, level: Option<Level>| {
        h_flex()
            .gap_3()
            .py_1p5()
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(px(130.)).flex_none().text_color(theme.muted_foreground).child(label))
            .child(div().flex_1().min_w_0().truncate().child(value))
            .when_some(level, |el, level| el.child(dot(level, cx)))
    };
    let (composition, composition_level) = match &s.gpu.renderer {
        Renderer::Metal { name, registry_id } if cfg!(target_os = "windows") && *registry_id != 0 => {
            (format!("Direct3D 11 · {name}"), Level::Ok)
        }
        Renderer::Metal { name, .. } if cfg!(target_os = "windows") => {
            (trf!("CPU · BGRA (respaldo, {name})", "CPU · BGRA (fallback, {name})"), Level::Warn)
        }
        Renderer::Metal { name, .. } => (format!("Metal · {name}"), Level::Ok),
        Renderer::Pending => (tr("Sin componer todavía", "Not compositing yet").into(), Level::Ok),
        Renderer::Failed => (tr("Sin GPU: no se pudo inicializar el compositor", "No GPU: could not initialize the compositor").into(), Level::Bad),
    };
    let encoder_rows: Vec<Div> = if s.encoders.is_empty() {
        let level = if configured == EncoderKind::H264Software { Level::Warn } else { Level::Ok };
        let value = trf!("{} · al emitir o grabar", "{} · when streaming or recording", encoder_name(configured, None));
        vec![row(tr("Codificación", "Encoding"), value, Some(level))]
    } else {
        s.encoders
            .iter()
            .map(|e| {
                let label = if s.encoders.len() > 1 && e.canvas == crate::config::Canvas::Vertical {
                    tr("Codificación (vertical)", "Encoding (vertical)")
                } else {
                    tr("Codificación", "Encoding")
                };
                let value = match &e.detail {
                    Some(detail) => format!("{detail} · {}", encoder_name(e.kind, Some(e))),
                    None => encoder_name(e.kind, Some(e)),
                };
                row(label, value, Some(encoder_level(e)))
            })
            .collect()
    };
    let usage = match (s.gpu.utilization, s.gpu.utilization_avg) {
        (Some(u), Some(avg)) => (trf!("{u:.0} % en todo el sistema", "{u:.0}% system-wide"), Some(if avg >= gpu::BUSY_PERCENT { Level::Warn } else { Level::Ok })),
        _ => (tr("No disponible", "Not available").to_string(), None),
    };
    let thermal = match s.gpu.thermal {
        Thermal::Nominal => ("Normal", Level::Ok),
        Thermal::Fair => (tr("Algo elevada", "Slightly elevated"), Level::Ok),
        Thermal::Serious => (
            if cfg!(target_os = "macos") {
                tr("Alta: macOS reduce el rendimiento", "High: macOS reduces performance")
            } else {
                tr("Alta: el sistema reduce el rendimiento", "High: system reduces performance")
            },
            Level::Warn,
        ),
        Thermal::Critical => (
            if cfg!(target_os = "macos") {
                tr("Crítica: macOS reduce mucho el rendimiento", "Critical: macOS greatly reduces performance")
            } else {
                tr("Crítica: el sistema reduce mucho el rendimiento", "Critical: system greatly reduces performance")
            },
            Level::Bad,
        ),
    };
    let gpu_engines = {
        let mut parts = Vec::new();
        if let Some(v) = s.gpu.engine_3d {
            parts.push(format!("3D {v:.0}%"));
        }
        if let Some(v) = s.gpu.engine_encode {
            parts.push(trf!("Cod. {v:.0}%", "Enc {v:.0}%"));
        }
        if let Some(v) = s.gpu.engine_decode {
            parts.push(trf!("Dec. {v:.0}%", "Dec {v:.0}%"));
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    };
    let vram = match (s.gpu.vram_used_mb, s.gpu.vram_budget_mb) {
        (Some(used), Some(budget)) if budget > 0.0 => {
            let pct = (used / budget * 100.0).clamp(0.0, 100.0);
            let lvl = if pct >= 90.0 { Level::Warn } else { Level::Ok };
            Some((format!("{used:.0} / {budget:.0} MiB ({pct:.0}%)"), lvl))
        }
        (Some(used), _) => Some((format!("{used:.0} MiB"), Level::Ok)),
        _ => None,
    };
    let cpu_summary = trf!(
        "{:.1} % ({:.1} % en 1 hilo · {} hilos)",
        "{:.1}% ({:.1}% 1-core · {} threads)",
        s.cpu_percent,
        s.cpu_one_core_percent,
        s.logical_cpus.max(1)
    );
    let render_summary = if s.frames_lagged > 0 {
        (
            trf!("{:.1} fps · {} frames perdidos", "{:.1} fps · {} lagged frames", s.render_fps, s.frames_lagged),
            Level::Warn,
        )
    } else {
        (format!("{:.1} fps · 0 lag", s.render_fps), Level::Ok)
    };
    let d3d11_active = cfg!(target_os = "windows")
        && matches!(s.gpu.renderer, Renderer::Metal { registry_id, .. } if registry_id != 0);
    v_flex()
        .text_sm()
        .child(row(tr("Composición", "Compositing"), composition, Some(composition_level)))
        .child(row(
            "Preview",
            if cfg!(target_os = "macos") {
                tr("Reescalado en la GPU desde la composición", "Scaled on the GPU from the composite").into()
            } else if d3d11_active {
                tr("Reescalado en Direct3D 11 (UI DirectX)", "Scaled on Direct3D 11 (DirectX UI)").into()
            } else {
                tr("Renderizado en DirectX (GPUI)", "Rendered in DirectX (GPUI)").into()
            },
            Some(composition_level),
        ))
        .children(encoder_rows)
        .child(row(tr("Uso de GPU", "GPU usage"), usage.0, usage.1))
        .when_some(gpu_engines, |el, engines| {
            el.child(row(tr("Motores GPU", "GPU engines"), engines, None))
        })
        .when_some(vram, |el, (vram_text, vram_lvl)| {
            el.child(row("VRAM", vram_text, Some(vram_lvl)))
        })
        .child(row(tr("CPU de la app", "App CPU"), cpu_summary, None))
        .child(row(tr("Memoria RAM", "Process RAM"), format!("{:.0} MiB", s.mem_mb), None))
        .child(row(tr("Renderizado", "Rendering"), render_summary.0, Some(render_summary.1)))
        .when(cfg!(target_os = "macos"), |el| {
            el.child(row(tr("Temperatura", "Temperature"), thermal.0.into(), Some(thermal.1)))
                .child(row(
                    tr("Bajo consumo", "Low Power Mode"),
                    if s.gpu.low_power_mode { tr("Activado", "On").into() } else { tr("Desactivado", "Off").into() },
                    Some(if s.gpu.low_power_mode { Level::Warn } else { Level::Ok }),
                ))
        })
}

fn encoder_name(kind: EncoderKind, status: Option<&EncoderStatus>) -> String {
    #[cfg(target_os = "windows")]
    {
        let codec = if kind.is_hevc() { "HEVC" } else { "H.264" };
        if let Some(name) = status.and_then(|s| s.name.as_deref()) {
            return match status.and_then(|s| s.hardware) {
                Some(true) => format!("{name} · hardware"),
                Some(false) => format!("{name} · CPU"),
                None => name.to_string(),
            };
        }
        match status.and_then(|s| s.hardware) {
            Some(true) => format!("Media Foundation {codec} · hardware"),
            Some(false) => format!("Media Foundation {codec} · CPU"),
            None => kind.label().into(),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let base = match kind {
            EncoderKind::H264Hardware => "VideoToolbox H.264",
            EncoderKind::HevcHardware => "VideoToolbox HEVC",
            EncoderKind::H264Software => tr("VideoToolbox H.264 por software (CPU)", "VideoToolbox H.264 software (CPU)"),
        };
        match (kind, status.and_then(|s| s.hardware)) {
            (EncoderKind::H264Software, _) => base.into(),
            (_, Some(true)) => format!("{base} · hardware (Media Engine)"),
            (_, Some(false)) => trf!("{base} · ¡en la CPU!", "{base} · on the CPU!"),
            (_, None) => format!("{base} · hardware"),
        }
    }
}

fn encoder_level(e: &EncoderStatus) -> Level {
    match (e.kind, e.hardware) {
        (EncoderKind::H264Software, _) => Level::Warn,
        (_, Some(false)) => Level::Bad,
        _ => Level::Ok,
    }
}

fn finding_card(ix: usize, f: Finding, main: &Entity<MainView>, cx: &App) -> Div {
    let theme = cx.theme();
    let accent = color(f.level, cx);
    let action = f.action.map(|fix| {
        let main = main.clone();
        let (label, icon) = match fix {
            Fix::UseHardwareEncoder => (tr("Usar H.264 por hardware", "Use hardware H.264"), IconName::Cpu),
            Fix::OpenBatterySettings => (tr("Abrir ajustes de batería", "Open battery settings"), IconName::ExternalLink),
            Fix::OpenVideoSettings => (tr("Ajustes de vídeo", "Video settings"), IconName::Settings),
        };
        Button::new(("gpu-fix", ix)).small().outline().icon(icon).label(label).on_click(move |_, window, cx| {
            apply(fix, &main, window, cx)
        })
    });
    v_flex()
        .gap_1()
        .p_3()
        .rounded(theme.radius)
        .border_1()
        .border_color(accent.opacity(0.35))
        .bg(accent.opacity(0.06))
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .text_color(accent)
                .child(Icon::new(if f.level == Level::Bad { IconName::CircleX } else { IconName::TriangleAlert }).small())
                .child(f.title),
        )
        .child(div().text_xs().child(f.why))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(trf!("Qué hacer: {}", "What to do: {}", f.fix)),
        )
        .when_some(action, |el, button| el.child(h_flex().pt_1().child(button)))
}

pub(super) fn apply(fix: Fix, main: &Entity<MainView>, window: &mut Window, cx: &mut App) {
    match fix {
        Fix::UseHardwareEncoder => {
            main.update(cx, |m, cx| {
                m.config.output.encoder = EncoderKind::H264Hardware;
                m.settings_changed(cx);
            });
        }
        Fix::OpenBatterySettings => cx.open_url(BATTERY_SETTINGS),
        Fix::OpenVideoSettings => {
            window.close_dialog(cx);
            // Pestañas de Ajustes: Emisión, Salida, Vídeo, Audio, Grabación.
            main.update(cx, |m, cx| settings::open_tab(m, 2, window, cx));
        }
    }
}
