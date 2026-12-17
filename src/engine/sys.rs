//! Utilidades comunes sobre buffers de vídeo y temporización.

#[cfg(target_os = "macos")]
pub use platform::cf::{as_cfdict, dict, set_bool};
#[allow(unused_imports)]
pub use platform::cv::{BufferPool, ColorMatrix, PixelBuffer};

/// Ejecuta `f` dentro de un `autoreleasepool` en macOS (en Windows es directo).
#[inline]
pub fn autoreleasepool<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(target_os = "macos")]
    {
        objc2::rc::autoreleasepool(|_| f())
    }
    #[cfg(not(target_os = "macos"))]
    {
        f()
    }
}

/// Rejilla común de presentación. Calcula cada límite desde el origen para que
/// 60 fotogramas duren exactamente un segundo, también tras horas de emisión.
pub fn video_ticks(at: std::time::Instant, fps: u32) -> (u64, std::time::Instant, std::time::Instant) {
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = *ORIGIN.get_or_init(|| at);
    let fps = u128::from(fps.max(1));
    let index = at.saturating_duration_since(origin).as_nanos() * fps / 1_000_000_000;
    let boundary = |i: u128| origin + Duration::from_nanos((i * 1_000_000_000).div_ceil(fps) as u64);
    (index as u64, boundary(index), boundary(index + 1))
}

/// Tiempo monotónico en nanosegundos.
pub fn now_ns() -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// ¿La imagen es negra (o casi)? Muestrea una rejilla de 48×27 puntos del plano
/// de luma (NV12) o de los colores (BGRA): barato, sólo para avisos.
#[cfg(target_os = "macos")]
pub fn is_black(frame: &PixelBuffer) -> bool {
    use objc2_core_video::kCVPixelFormatType_32BGRA;
    let (w, h) = (frame.width(), frame.height());
    if w == 0 || h == 0 {
        return false;
    }
    let planar = frame.is_planar();
    if !planar && frame.pixel_format() != kCVPixelFormatType_32BGRA {
        return false;
    }
    let Some(lock) = frame.lock_read() else { return false };
    let Some(plane) = lock.plane(0) else { return false };
    let bytes_per_pixel = if planar { 1 } else { 4 };
    for gy in 0..27 {
        let y = (gy * 2 + 1) * h / 54;
        for gx in 0..48 {
            let x = (gx * 2 + 1) * w / 96;
            let at = y * plane.stride + x * bytes_per_pixel;
            let value = if planar {
                plane.data.get(at).copied()
            } else {
                plane.data.get(at..at + 3).map(|px| px[0].max(px[1]).max(px[2]))
            };
            let Some(value) = value else { return false };
            // Negro en rango vídeo es 16; se deja margen para el ruido.
            if value > 30 {
                return false;
            }
        }
    }
    true
}

#[cfg(target_os = "windows")]
pub fn is_black(frame: &PixelBuffer) -> bool {
    let (w, h) = (frame.width(), frame.height());
    if w == 0 || h == 0 {
        return false;
    }
    // Never force a GPU-to-CPU readback just for periodic health checks.
    if frame.is_gpu() {
        return false;
    }
    if let Some((data, y_stride, _, _, _)) = frame.nv12_cpu_planes() {
        for gy in 0..27 {
            let y = (gy * 2 + 1) * h / 54;
            for gx in 0..48 {
                let x = (gx * 2 + 1) * w / 96;
                let Some(&luma) = data.get(y * y_stride + x) else { return false };
                if luma > 30 {
                    return false;
                }
            }
        }
        return true;
    }
    let data = frame.bgra();
    let stride = frame.stride();
    for gy in 0..27 {
        let y = (gy * 2 + 1) * h / 54;
        for gx in 0..48 {
            let x = (gx * 2 + 1) * w / 96;
            let at = y * stride + x * 4;
            let Some(px) = data.get(at..at + 3) else { return false };
            if px[0].max(px[1]).max(px[2]) > 30 {
                return false;
            }
        }
    }
    true
}
