//! Windows BGRA pixel buffer and NV12 conversion helpers (mirrors macOS `cv`).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_BUF_ID: AtomicU64 = AtomicU64::new(1);

/// Color matrix for YUV encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMatrix {
    Bt709,
    Bt601,
}

#[derive(Debug)]
pub struct PixelBufferData {
    pub id: u64,
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    /// True when every pixel is known to have alpha == 255 (e.g. display/camera frames).
    pub opaque: bool,
    /// Top-down 32-bit BGRA pixels (length >= height * stride).
    bgra: Vec<u8>,
    pub(super) layers: Vec<(PixelBuffer, usize, usize)>,
    flattened: std::sync::OnceLock<Vec<u8>>,
}

/// Thread-safe, zero-copy-cloneable BGRA video frame buffer.
#[derive(Clone, Debug)]
pub struct PixelBuffer(pub Arc<PixelBufferData>);

impl PartialEq for PixelBuffer {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for PixelBuffer {}

impl PixelBuffer {
    pub fn new_bgra(width: usize, height: usize, bgra: Vec<u8>) -> Option<Self> {
        let stride = width.checked_mul(4)?;
        if width == 0 || height == 0 || bgra.len() < stride.checked_mul(height)? {
            return None;
        }
        let id = NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed);
        Some(Self(Arc::new(PixelBufferData { id, width, height, stride, opaque: false, bgra, layers: Vec::new(), flattened: Default::default() })))
    }

    pub fn new_bgra_opaque(width: usize, height: usize, bgra: Vec<u8>) -> Option<Self> {
        let stride = width.checked_mul(4)?;
        if width == 0 || height == 0 || bgra.len() < stride.checked_mul(height)? {
            return None;
        }
        let id = NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed);
        Some(Self(Arc::new(PixelBufferData { id, width, height, stride, opaque: true, bgra, layers: Vec::new(), flattened: Default::default() })))
    }

    pub fn new_bgra_strided(width: usize, height: usize, stride: usize, bgra: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 || stride < width.checked_mul(4)? || bgra.len() < stride.checked_mul(height)? {
            return None;
        }
        let id = NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed);
        Some(Self(Arc::new(PixelBufferData { id, width, height, stride, opaque: false, bgra, layers: Vec::new(), flattened: Default::default() })))
    }

    pub fn solid(width: usize, height: usize, rgb: u32) -> Option<Self> {
        let count = width.checked_mul(height)?;
        if count == 0 {
            return None;
        }
        let r = ((rgb >> 16) & 0xFF) as u8;
        let g = ((rgb >> 8) & 0xFF) as u8;
        let b = (rgb & 0xFF) as u8;
        let mut bgra = Vec::with_capacity(count * 4);
        for _ in 0..count {
            bgra.extend_from_slice(&[b, g, r, 255]);
        }
        Self::new_bgra_opaque(width, height, bgra)
    }

    pub fn width(&self) -> usize {
        self.0.width
    }

    pub fn height(&self) -> usize {
        self.0.height
    }

    pub fn stride(&self) -> usize {
        self.0.stride
    }

    pub fn bgra(&self) -> &[u8] {
        if self.0.layers.is_empty() {
            return &self.0.bgra;
        }
        self.0.flattened.get_or_init(|| {
            let mut dst = vec![0; self.stride() * self.height()];
            for (frame, x, y) in &self.0.layers {
                for row in 0..frame.height() {
                    let offset = (row + y) * self.stride() + x * 4;
                    let src = row * frame.stride();
                    let len = frame.width() * 4;
                    dst[offset..offset + len].copy_from_slice(&frame.bgra()[src..src + len]);
                }
            }
            dst
        })
    }

    /// Defer compositing until the encoder uploads the layers or a CPU consumer reads them.
    pub fn opaque_layers(layers: Vec<(Self, usize, usize)>) -> Option<Self> {
        let (base, 0, 0) = layers.first()? else { return None };
        let (width, height) = (base.width(), base.height());
        for (frame, x, y) in &layers {
            if !frame.is_opaque() || frame.is_layered()
                || x.checked_add(frame.width())? > width || y.checked_add(frame.height())? > height {
                return None;
            }
        }
        Some(Self(Arc::new(PixelBufferData {
            id: NEXT_BUF_ID.fetch_add(1, Ordering::Relaxed),
            width, height, stride: width * 4, opaque: true,
            bgra: Vec::new(), layers, flattened: Default::default(),
        })))
    }

    pub fn is_layered(&self) -> bool {
        !self.0.layers.is_empty()
    }

    pub fn is_planar(&self) -> bool {
        false
    }

    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn is_opaque(&self) -> bool {
        self.0.opaque
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Convert BGRA frame into BT.709 video-range NV12 (for H.264 Media Foundation encoder).
    pub fn to_nv12(&self, target_w: usize, target_h: usize) -> Vec<u8> {
        let mut out = Vec::new();
        self.write_nv12_into(target_w, target_h, &mut out);
        out
    }

    /// Convert BGRA frame into BT.709 video-range NV12, reusing `out` without reallocating.
    pub fn write_nv12_into(&self, target_w: usize, target_h: usize, out: &mut Vec<u8>) {
        let w = (target_w & !1).max(2);
        let h = (target_h & !1).max(2);
        let y_size = w * h;
        let total = y_size + y_size / 2;
        if out.len() != total {
            out.resize(total, 0);
        }
        let (y_plane, uv_plane) = out.split_at_mut(y_size);

        let src_w = self.0.width;
        let src_h = self.0.height;
        let src_stride = self.0.stride;
        let src = self.bgra();

        if src_w == w && src_h == h {
            type Converter = unsafe fn(&[u8], &[u8], &mut [u8], &mut [u8], &mut [u8]);
            let convert: Converter = convert_rows;
            #[cfg(target_arch = "x86_64")]
            let convert: Converter = if is_x86_feature_detected!("avx2") { convert_rows_avx2 } else { convert };
            // Process 2 rows at a time to maximize L1 cache locality (read BGRA once for both Y and UV).
            for pair in 0..(h / 2) {
                let row0 = pair * 2;
                let s0 = &src[row0 * src_stride..row0 * src_stride + w * 4];
                let s1 = &src[(row0 + 1) * src_stride..(row0 + 1) * src_stride + w * 4];
                let (y0, y1) = y_plane[row0 * w..(row0 + 2) * w].split_at_mut(w);
                let uv = &mut uv_plane[pair * w..(pair + 1) * w];

                // SAFETY: The AVX2 implementation is selected only after CPU detection.
                unsafe { convert(s0, s1, y0, y1, uv) };
            }
        } else {
            for row in 0..h {
                let sy = (row * src_h / h).min(src_h - 1);
                let srow = &src[sy * src_stride..];
                let yrow = &mut y_plane[row * w..(row + 1) * w];
                for x in 0..w {
                    let sx = (x * src_w / w).min(src_w - 1);
                    let px = sx * 4;
                    let b = srow[px] as i32;
                    let g = srow[px + 1] as i32;
                    let r = srow[px + 2] as i32;
                    yrow[x] = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16) as u8;
                }
            }
            for row in (0..h).step_by(2) {
                let sy = (row * src_h / h).min(src_h - 1);
                let srow = &src[sy * src_stride..];
                let uvrow = &mut uv_plane[(row / 2) * w..(row / 2 + 1) * w];
                for x in (0..w).step_by(2) {
                    let sx = (x * src_w / w).min(src_w - 1);
                    let px = sx * 4;
                    let b = srow[px] as i32;
                    let g = srow[px + 1] as i32;
                    let r = srow[px + 2] as i32;
                    uvrow[x] = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128) as u8;
                    uvrow[x + 1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128) as u8;
                }
            }
        }
    }
}

/// Simple buffer pool placeholder matching macOS `BufferPool` shape.
pub struct BufferPool {
    pub width: u32,
    pub height: u32,
}

impl BufferPool {
    pub fn new(width: u32, height: u32, _format: u32, _matrix: ColorMatrix) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        Some(Self { width, height })
    }

    pub fn next(&self) -> Option<PixelBuffer> {
        let len = (self.width as usize).checked_mul(self.height as usize)?.checked_mul(4)?;
        PixelBuffer::new_bgra(self.width as usize, self.height as usize, vec![0u8; len])
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn convert_rows_avx2(s0: &[u8], s1: &[u8], y0: &mut [u8], y1: &mut [u8], uv: &mut [u8]) {
    convert_rows(s0, s1, y0, y1, uv);
}

#[inline(always)]
fn convert_rows(s0: &[u8], s1: &[u8], y0: &mut [u8], y1: &mut [u8], uv: &mut [u8]) {
    for (((c0, c1), (dy0, dy1)), duv) in s0
        .chunks_exact(8)
        .zip(s1.chunks_exact(8))
        .zip(y0.chunks_exact_mut(2).zip(y1.chunks_exact_mut(2)))
        .zip(uv.chunks_exact_mut(2))
    {
        let (b00, g00, r00) = (c0[0] as i32, c0[1] as i32, c0[2] as i32);
        let (b01, g01, r01) = (c0[4] as i32, c0[5] as i32, c0[6] as i32);
        let (b10, g10, r10) = (c1[0] as i32, c1[1] as i32, c1[2] as i32);
        let (b11, g11, r11) = (c1[4] as i32, c1[5] as i32, c1[6] as i32);

        // BT.709 limited-range luma
        dy0[0] = (((47 * r00 + 157 * g00 + 16 * b00 + 128) >> 8) + 16) as u8;
        dy0[1] = (((47 * r01 + 157 * g01 + 16 * b01 + 128) >> 8) + 16) as u8;
        dy1[0] = (((47 * r10 + 157 * g10 + 16 * b10 + 128) >> 8) + 16) as u8;
        dy1[1] = (((47 * r11 + 157 * g11 + 16 * b11 + 128) >> 8) + 16) as u8;

        // 2x2 averaged BT.709 limited-range chroma
        let b = (b00 + b01 + b10 + b11 + 2) >> 2;
        let g = (g00 + g01 + g10 + g11 + 2) >> 2;
        let r = (r00 + r01 + r10 + r11 + 2) >> 2;
        duv[0] = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128) as u8;
        duv[1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128) as u8;
    }
}

#[test]
fn opaque_layers_validate_bounds_and_preserve_paint_order() {
    let base = PixelBuffer::solid(4, 4, 0x112233).unwrap();
    let red = PixelBuffer::solid(2, 2, 0xff0000).unwrap();
    let blue = PixelBuffer::solid(1, 1, 0xff).unwrap();
    let frame = PixelBuffer::opaque_layers(vec![
        (base.clone(), 0, 0), (red.clone(), 2, 2), (blue, 3, 3),
    ]).unwrap();
    assert_eq!(&frame.bgra()[..4], &[0x33, 0x22, 0x11, 255]);
    assert_eq!(&frame.bgra()[40..44], &[0, 0, 255, 255]);
    assert_eq!(&frame.bgra()[60..64], &[255, 0, 0, 255]);
    assert!(PixelBuffer::opaque_layers(vec![(base.clone(), 0, 0), (red, 3, 2)]).is_none());
    let alpha = PixelBuffer::new_bgra(1, 1, vec![0; 4]).unwrap();
    assert!(PixelBuffer::opaque_layers(vec![(base, 0, 0), (alpha, 0, 0)]).is_none());
}
