/// Ajustes que se incrustan al compilar (los leen `option_env!`). No van en el
/// código: cada build usa los suyos, del entorno o de `.env.local` (ignorado por git).
const BUILD_SETTINGS: [&str; 3] = [
    "PHOENIX_LIVE_TWITCH_CLIENT_ID",
    "PHOENIX_LIVE_YOUTUBE_CLIENT_ID",
    "PHOENIX_LIVE_YOUTUBE_CLIENT_SECRET",
];

fn main() {
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    if target_os == "macos" {
        // Incrusta Info.plist en el binario para que macOS muestre los diálogos de
        // permisos (cámara, micrófono) también al ejecutar con `cargo run`, sin bundle.
        let plist = root.join("resources/Info.plist");
        println!("cargo:rerun-if-changed={}", plist.display());
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}", plist.display());
    }

    if target_os == "windows" {
        embed_windows_icon(&root);
    }

    // Lo que ya viene en el entorno manda sobre `.env.local`. Si el archivo no
    // existe no se vigila (Cargo recompilaría siempre): tras crearlo, `touch build.rs`.
    for key in BUILD_SETTINGS {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let env_file = root.join(".env.local");
    let Ok(text) = std::fs::read_to_string(&env_file) else { return };
    println!("cargo:rerun-if-changed={}", env_file.display());
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        let Some((key, value)) = line.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim().trim_matches('"'));
        if BUILD_SETTINGS.contains(&key) && !value.is_empty() && std::env::var_os(key).is_none() {
            println!("cargo:rustc-env={key}={value}");
        }
    }
}

#[cfg(target_os = "windows")]
fn embed_windows_icon(root: &std::path::Path) {
    let res_dir = root.join("resources");
    let rc = res_dir.join("phoenix-live.rc");
    let ico = res_dir.join("AppIcon.ico");
    println!("cargo:rerun-if-changed={}", rc.display());
    println!("cargo:rerun-if-changed={}", ico.display());
    let _ = embed_resource::compile(&rc, embed_resource::ParamsIncludeDirs([&res_dir]));
}

#[cfg(not(target_os = "windows"))]
fn embed_windows_icon(_root: &std::path::Path) {}
