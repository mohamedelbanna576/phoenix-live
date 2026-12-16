//! Interfaz GPUI: arranque de la app, tema, recursos y utilidades compartidas.

mod about;
mod clipboard;
mod dialogs;
mod gpu;
mod history;
mod main_view;
mod measured;
mod meters;
mod settings;
mod chat;
mod live_panel;
mod twitch;
mod update;
mod youtube;
#[cfg(test)]
mod mouse_tests;
#[cfg(test)]
mod ui_tests;

use crate::config::{Config, Platform};
use crate::i18n::tr;
use gpui_kit::component::{Icon, Sizable as _, Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use std::borrow::Cow;

actions!(
    phoenix_live,
    [
        Quit, ShowAbout, OpenSettings, ToggleStream, ToggleRecord, ToggleReplay, SaveReplay, DeleteSelected, NudgeLeft, NudgeRight, NudgeUp, NudgeDown,
        Scene1, Scene2, Scene3, Scene4, Scene5, Scene6, Scene7, Scene8, Scene9, Undo, Redo, CopyItem, PasteItem,
        ToggleChatPanel, ChatZoomIn, ChatZoomOut, CheckForUpdates
    ]
);

/// Iconos propios (SVG estilo Lucide) que complementan el set incluido en gpui-kit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppIcon {
    Monitor,
    Window,
    Camera,
    Image,
    Type,
    Lock,
    Unlock,
    Volume,
    VolumeOff,
    MicOff,
    Radio,
    Record,
    Pencil,
    Layers,
    Timer,
    Play,
    Pause,
    RotateCcw,
    Film,
    MessageSquare,
    MessagesSquare,
    Send,
    LogIn,
    Wrench,
    BadgeCheck,
    MonitorUp,
    Blend,
    Smartphone,
    Megaphone,
    Gift,
    Users,
    Flame,
    Sparkles,
    Star,
}

impl AppIcon {
    fn path(self) -> &'static str {
        match self {
            AppIcon::Monitor => "phoenix-live/monitor.svg",
            AppIcon::Window => "phoenix-live/window.svg",
            AppIcon::Camera => "phoenix-live/camera.svg",
            AppIcon::Image => "phoenix-live/image.svg",
            AppIcon::Type => "phoenix-live/type.svg",
            AppIcon::Lock => "phoenix-live/lock.svg",
            AppIcon::Unlock => "phoenix-live/unlock.svg",
            AppIcon::Volume => "phoenix-live/volume.svg",
            AppIcon::VolumeOff => "phoenix-live/volume-off.svg",
            AppIcon::MicOff => "phoenix-live/mic-off.svg",
            AppIcon::Radio => "phoenix-live/radio.svg",
            AppIcon::Record => "phoenix-live/record.svg",
            AppIcon::Pencil => "phoenix-live/pencil.svg",
            AppIcon::Layers => "phoenix-live/layers.svg",
            AppIcon::Timer => "phoenix-live/timer.svg",
            AppIcon::Play => "phoenix-live/play.svg",
            AppIcon::Pause => "phoenix-live/pause.svg",
            AppIcon::RotateCcw => "phoenix-live/rotate-ccw.svg",
            AppIcon::Film => "phoenix-live/film.svg",
            AppIcon::MessageSquare => "phoenix-live/message-square.svg",
            AppIcon::MessagesSquare => "phoenix-live/messages-square.svg",
            AppIcon::Send => "phoenix-live/send.svg",
            AppIcon::LogIn => "phoenix-live/log-in.svg",
            AppIcon::Wrench => "phoenix-live/wrench.svg",
            AppIcon::BadgeCheck => "phoenix-live/badge-check.svg",
            AppIcon::MonitorUp => "phoenix-live/monitor-up.svg",
            AppIcon::Blend => "phoenix-live/blend.svg",
            AppIcon::Smartphone => "phoenix-live/smartphone.svg",
            AppIcon::Megaphone => "phoenix-live/megaphone.svg",
            AppIcon::Gift => "phoenix-live/gift.svg",
            AppIcon::Users => "phoenix-live/users.svg",
            AppIcon::Flame => "phoenix-live/flame.svg",
            AppIcon::Sparkles => "phoenix-live/sparkles.svg",
            AppIcon::Star => "phoenix-live/star.svg",
        }
    }

    pub fn icon(self) -> Icon {
        Icon::default().path(self.path())
    }
}

macro_rules! embedded_icons {
    ($($name:literal),* $(,)?) => {
        &[$((concat!("phoenix-live/", $name, ".svg"),
            include_bytes!(concat!("../../resources/icons/", $name, ".svg")) as &[u8])),*]
    };
}

const ICONS: &[(&str, &[u8])] = embedded_icons![
    "monitor", "window", "camera", "image", "type", "lock", "unlock", "volume", "volume-off", "mic-off",
    "radio", "record", "pencil", "layers", "timer", "play", "pause", "rotate-ccw",
    "film", "message-square", "messages-square", "send", "log-in", "wrench", "badge-check", "monitor-up", "blend", "smartphone",
    "megaphone", "gift", "users", "flame", "sparkles", "star", "twitch",
];

/// Logos oficiales a color (Simple Icons, CC0). Se pintan con `img()`, que
/// respeta los colores del SVG; `svg()` sólo admite un color.
const PLATFORM_LOGOS: &[(&str, &[u8])] = &[
    ("phoenix-live/app-icon.png", include_bytes!("../../resources/AppIcon.png")),
    ("phoenix-live/platforms/youtube.svg", include_bytes!("../../resources/platforms/youtube.svg")),
    ("phoenix-live/platforms/twitch.svg", include_bytes!("../../resources/platforms/twitch.svg")),
    ("phoenix-live/platforms/kick.svg", include_bytes!("../../resources/platforms/kick.svg")),
    ("phoenix-live/platforms/instagram.svg", include_bytes!("../../resources/platforms/instagram.svg")),
    ("phoenix-live/platforms/tiktok.svg", include_bytes!("../../resources/platforms/tiktok.svg")),
    ("phoenix-live/platforms/x.svg", include_bytes!("../../resources/platforms/x.svg")),
    ("phoenix-live/platforms/facebook.svg", include_bytes!("../../resources/platforms/facebook.svg")),
];

/// Morado de Twitch.
pub const TWITCH_PURPLE: u32 = 0x9146FF;

/// Logo de Twitch de un solo color (el del texto), como los demás iconos: el
/// contorno con los ojos (el logo a color, como máscara, sale macizo).
pub fn twitch_glyph() -> Icon {
    Icon::default().path("phoenix-live/twitch.svg")
}

/// Logo de la plataforma a 18 px. RTMP personalizado usa un icono genérico.
pub fn platform_logo(platform: Platform, muted: Hsla) -> AnyElement {
    platform_logo_sized(platform, 18., muted)
}

pub fn platform_logo_sized(platform: Platform, size: f32, muted: Hsla) -> AnyElement {
    let path = match platform {
        Platform::YouTube => "phoenix-live/platforms/youtube.svg",
        Platform::Twitch => "phoenix-live/platforms/twitch.svg",
        Platform::Kick => "phoenix-live/platforms/kick.svg",
        Platform::Instagram => "phoenix-live/platforms/instagram.svg",
        Platform::TikTok => "phoenix-live/platforms/tiktok.svg",
        Platform::X => "phoenix-live/platforms/x.svg",
        Platform::Facebook => "phoenix-live/platforms/facebook.svg",
        Platform::Custom => {
            return div()
                .flex()
                .flex_none()
                .size(px(size))
                .items_center()
                .justify_center()
                .child(AppIcon::Radio.icon().small().text_color(muted))
                .into_any_element();
        }
    };
    img(path).flex_none().size(px(size)).into_any_element()
}

/// Recursos de gpui-kit más los iconos propios incrustados en el binario.
struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = ICONS.iter().chain(PLATFORM_LOGOS).find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

/// Colores propios que no forman parte del tema de componentes.
pub mod palette {
    use gpui_kit::{Hsla, rgb};

    pub fn live() -> Hsla {
        rgb(0xFF3B4E).into()
    }
    pub fn ok() -> Hsla {
        rgb(0x34D399).into()
    }
    pub fn warn() -> Hsla {
        rgb(0xFBBF24).into()
    }
    pub fn panel() -> Hsla {
        rgb(0x15171C).into()
    }
    #[allow(dead_code)]
    pub fn panel_header() -> Hsla {
        rgb(0x1A1D23).into()
    }
    pub fn row_hover() -> Hsla {
        rgb(0x1F232B).into()
    }
    pub fn row_selected() -> Hsla {
        rgb(0x2F1E16).into()
    }
    pub fn stage() -> Hsla {
        rgb(0x08090B).into()
    }
    pub fn accent() -> Hsla {
        rgb(0xFF661A).into()
    }
}

fn apply_theme(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |t| {
        t.background = rgb(0x0E0F13).into();
        t.foreground = rgb(0xE6E8EE).into();
        t.border = rgb(0x24272F).into();
        t.input = rgb(0x2C303A).into();
        t.muted = rgb(0x1C1F26).into();
        t.muted_foreground = rgb(0x8B93A7).into();
        t.primary = palette::accent();
        t.primary_hover = rgb(0xFF7D3B).into();
        t.primary_active = rgb(0xE0530E).into();
        t.primary_foreground = rgb(0xFFFFFF).into();
        t.ring = palette::accent();
        t.button_primary = palette::accent();
        t.button_primary_hover = rgb(0xFF7D3B).into();
        t.button_primary_active = rgb(0xE0530E).into();
        t.button_primary_foreground = rgb(0xFFFFFF).into();
        t.button_danger = palette::live();
        t.button_danger_hover = rgb(0xFF5A6A).into();
        t.button_danger_active = rgb(0xE5303F).into();
        t.button_danger_foreground = rgb(0xFFFFFF).into();
        t.secondary = rgb(0x1F232B).into();
        t.secondary_hover = rgb(0x272C36).into();
        t.secondary_active = rgb(0x2E3440).into();
        t.popover = rgb(0x181B21).into();
        t.title_bar = rgb(0x111318).into();
        t.title_bar_border = rgb(0x24272F).into();
        t.danger = palette::live();
        t.danger_hover = rgb(0xFF5A6A).into();
        t.danger_active = rgb(0xE5303F).into();
        t.slider_bar = palette::accent();
        t.radius = px(6.);
        t.radius_lg = px(10.);
        t.font_size = px(13.);
    });
}

fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-shift-s", ToggleStream, None),
        KeyBinding::new("cmd-shift-r", ToggleRecord, None),
        KeyBinding::new("cmd-shift-b", ToggleReplay, None),
        KeyBinding::new("cmd-shift-p", SaveReplay, None),
        KeyBinding::new("cmd-1", Scene1, None),
        KeyBinding::new("cmd-2", Scene2, None),
        KeyBinding::new("cmd-3", Scene3, None),
        KeyBinding::new("cmd-4", Scene4, None),
        KeyBinding::new("cmd-5", Scene5, None),
        KeyBinding::new("cmd-6", Scene6, None),
        KeyBinding::new("cmd-7", Scene7, None),
        KeyBinding::new("cmd-8", Scene8, None),
        KeyBinding::new("cmd-9", Scene9, None),
        // En teclados donde «+» va con mayúsculas, ⌘= también agranda.
        KeyBinding::new("cmd-+", ChatZoomIn, None),
        KeyBinding::new("cmd-=", ChatZoomIn, None),
        KeyBinding::new("cmd--", ChatZoomOut, None),
        KeyBinding::new("backspace", DeleteSelected, Some("PhoenixLive")),
        KeyBinding::new("delete", DeleteSelected, Some("PhoenixLive")),
        KeyBinding::new("left", NudgeLeft, Some("PhoenixLive")),
        KeyBinding::new("right", NudgeRight, Some("PhoenixLive")),
        KeyBinding::new("up", NudgeUp, Some("PhoenixLive")),
        KeyBinding::new("down", NudgeDown, Some("PhoenixLive")),
        // En el contexto de la ventana principal: dentro de un campo de texto
        // ganan los atajos propios del campo (deshacer texto, copiar texto).
        KeyBinding::new("cmd-z", Undo, Some("PhoenixLive")),
        KeyBinding::new("cmd-shift-z", Redo, Some("PhoenixLive")),
        KeyBinding::new("cmd-y", Redo, Some("PhoenixLive")),
        KeyBinding::new("cmd-c", CopyItem, Some("PhoenixLive")),
        KeyBinding::new("cmd-v", PasteItem, Some("PhoenixLive")),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        KeyBinding::new("alt-f4", Quit, None),
        KeyBinding::new("ctrl-q", Quit, None),
        KeyBinding::new("ctrl-,", OpenSettings, None),
        KeyBinding::new("ctrl-shift-s", ToggleStream, None),
        KeyBinding::new("ctrl-shift-r", ToggleRecord, None),
        KeyBinding::new("ctrl-shift-b", ToggleReplay, None),
        KeyBinding::new("ctrl-shift-p", SaveReplay, None),
        KeyBinding::new("ctrl-1", Scene1, None),
        KeyBinding::new("ctrl-2", Scene2, None),
        KeyBinding::new("ctrl-3", Scene3, None),
        KeyBinding::new("ctrl-4", Scene4, None),
        KeyBinding::new("ctrl-5", Scene5, None),
        KeyBinding::new("ctrl-6", Scene6, None),
        KeyBinding::new("ctrl-7", Scene7, None),
        KeyBinding::new("ctrl-8", Scene8, None),
        KeyBinding::new("ctrl-9", Scene9, None),
        KeyBinding::new("ctrl-+", ChatZoomIn, None),
        KeyBinding::new("ctrl-=", ChatZoomIn, None),
        KeyBinding::new("ctrl--", ChatZoomOut, None),
        KeyBinding::new("backspace", DeleteSelected, Some("PhoenixLive")),
        KeyBinding::new("delete", DeleteSelected, Some("PhoenixLive")),
        KeyBinding::new("left", NudgeLeft, Some("PhoenixLive")),
        KeyBinding::new("right", NudgeRight, Some("PhoenixLive")),
        KeyBinding::new("up", NudgeUp, Some("PhoenixLive")),
        KeyBinding::new("down", NudgeDown, Some("PhoenixLive")),
        KeyBinding::new("ctrl-z", Undo, Some("PhoenixLive")),
        KeyBinding::new("ctrl-shift-z", Redo, Some("PhoenixLive")),
        KeyBinding::new("ctrl-y", Redo, Some("PhoenixLive")),
        KeyBinding::new("ctrl-c", CopyItem, Some("PhoenixLive")),
        KeyBinding::new("ctrl-v", PasteItem, Some("PhoenixLive")),
    ]);
}

/// Menús de la app, en el idioma actual (se rehacen al cambiarlo).
pub fn set_menus(cx: &mut App) {
    cx.set_menus([
        Menu::new("Phoenix Live").items([
            MenuItem::action(tr("Acerca de Phoenix Live", "About Phoenix Live"), ShowAbout),
            MenuItem::action(tr("Buscar actualizaciones…", "Check for Updates…"), CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action(tr("Ajustes…", "Settings…"), OpenSettings),
            MenuItem::separator(),
            MenuItem::action(tr("Salir de Phoenix Live", "Quit Phoenix Live"), Quit),
        ]),
        Menu::new(tr("Edición", "Edit")).items([
            MenuItem::action(tr("Deshacer", "Undo"), Undo),
            MenuItem::action(tr("Rehacer", "Redo"), Redo),
            MenuItem::separator(),
            MenuItem::action(tr("Copiar escena o fuente", "Copy Scene or Source"), CopyItem),
            MenuItem::action(tr("Pegar", "Paste"), PasteItem),
        ]),
        Menu::new(tr("Emisión", "Stream")).items([
            MenuItem::action(tr("Iniciar / detener transmisión", "Start / Stop Streaming"), ToggleStream),
            MenuItem::action(tr("Iniciar / detener grabación", "Start / Stop Recording"), ToggleRecord),
            MenuItem::separator(),
            MenuItem::action(tr("Mostrar / ocultar panel de chat", "Show / Hide Chat Panel"), ToggleChatPanel),
        ]),
    ]);
}

pub fn run() {
    gpui_kit::application().with_assets(AppAssets).with_quit_mode(QuitMode::LastWindowClosed).run(
        |cx: &mut App| {
            gpui_kit::init(cx);
            apply_theme(cx);
            bind_keys(cx);
            // El idioma del sistema antes de cargar: una configuración nueva crea
            // su escena por defecto con el nombre en ese idioma.
            crate::i18n::apply(crate::i18n::Language::System);
            let config = Config::load();
            crate::i18n::apply(config.ui.language);
            set_menus(cx);
            let bounds = Bounds::centered(None, size(px(1320.), px(860.)), cx);
            let opened = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(1040.), px(640.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Phoenix Live".into()),
                        // gpui-component coloca los semáforos para una barra de 34 px (y = 9);
                        // la nuestra es más alta, así que los bajamos para centrarlos.
                        traffic_light_position: Some(point(px(9.), px(9. + (main_view::TOP_HEIGHT - 34.) / 2.))),
                        ..TitleBar::title_bar_options()
                    }),
                    ..TitleBar::window_options()
                },
                cx,
                |window, cx| {
                    #[cfg(target_os = "windows")]
                    ::platform::window::apply_app_icon();
                    cx.new(|cx| main_view::Shell::new(config, window, cx))
                },
            );
            if let Err(error) = opened {
                eprintln!("{}", trf!("No se pudo abrir la ventana: {error:#}", "Could not open the window: {error:#}"));
                cx.quit();
                return;
            }
            cx.activate(true);
        },
    );
}

/// Cifras de ancho fijo (OpenType `tnum`): un contador que cambia no mueve lo
/// que tiene al lado.
pub fn tabular_figures() -> FontFeatures {
    FontFeatures(std::sync::Arc::new(vec![("tnum".into(), 1)]))
}

/// Texto que ocupa al menos el ancho de `template` (más si no cabe), para que
/// la barra de estado no baile cuando cambian las cifras. Con
/// [`tabular_figures`], basta con que la plantilla tenga tantos dígitos como el
/// valor más largo esperado.
pub fn steady(text: impl Into<SharedString>, template: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .whitespace_nowrap()
        // Sin alto ni pintura: sólo aporta su ancho.
        .child(div().h_0().overflow_hidden().child(template))
        .child(text.into())
}

/// "01:02:03"
pub fn format_clock(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
}

pub fn format_bytes(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= 1024.0 * MB { format!("{:.2} GB", b / (1024.0 * MB)) } else { format!("{:.1} MB", b / MB) }
}

/// Acepta "#RRGGBB", "RRGGBB" o "#RGB".
pub fn parse_hex_color(text: &str) -> Option<u32> {
    let hex = text.trim().trim_start_matches('#');
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok(),
        3 => {
            let v = u32::from_str_radix(hex, 16).ok()?;
            let (r, g, b) = ((v >> 8) & 0xF, (v >> 4) & 0xF, v & 0xF);
            Some((r * 17) << 16 | (g * 17) << 8 | (b * 17))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn formats() {
        assert_eq!(format_clock(3723), "01:02:03");
        assert_eq!(format_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[core::prelude::v1::test]
    fn hex_colors() {
        assert_eq!(parse_hex_color("#FF8800"), Some(0xFF8800));
        assert_eq!(parse_hex_color("abc"), Some(0xAABBCC));
        assert_eq!(parse_hex_color(" #0f0 "), Some(0x00FF00));
        assert_eq!(parse_hex_color("#12345"), None);
        assert_eq!(parse_hex_color("zzzzzz"), None);
    }
}
