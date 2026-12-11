//! Windows BGRA pixel buffer and NV12 conversion helpers (mirrors macOS `cv`).

use std::sync::Arc;

/// Color matrix for YUV encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMatrix {
    Bt709,
    Bt601,
}

#[derive(Debug)]
pub struct PixelBufferData {
    pub width: usize,
    pub height: usize,
    pub stride: usize,
    /// Top-down 32-bit BGRA pixels (length >= height * stride).
    pub bgra: Vec<u8>,
}

/// Thread-safe, zero-copy-cloneable BGRA video frame buffer.
#[derive(Clone, Debug)]
pub struct PixelBuffer(pub Arc<PixelBufferData>);

impl PixelBuffer {
    pub fn new_bgra(width: usize, height: usize, bgra: Vec<u8>) -> Option<Self> {
        let stride = width.checked_mul(4)?;
        if width == 0 || height == 0 || bgra.len() < stride.checked_mul(height)? {
            return None;
        }
        Some(Self(Arc::new(PixelBufferData { width, height, stride, bgra })))
    }

    pub fn new_bgra_strided(width: usize, height: usize, stride: usize, bgra: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 || stride < width.checked_mul(4)? || bgra.len() < stride.checked_mul(height)? {
            return None;
        }
        Some(Self(Arc::new(PixelBufferData { width, height, stride, bgra })))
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
        Self::new_bgra(width, height, bgra)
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
        &self.0.bgra
    }

    pub fn is_planar(&self) -> bool {
        false
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Convert BGRA frame into BT.709 video-range NV12 (for H.264 Media Foundation encoder).
    pub fn to_nv12(&self, target_w: usize, target_h: usize) -> Vec<u8> {
        let w = (target_w & !1).max(2);
        let h = (target_h & !1).max(2);
        let y_size = w * h;
        let mut out = vec![0u8; y_size + y_size / 2];
        let (y_plane, uv_plane) = out.split_at_mut(y_size);

        let src_w = self.0.width;
        let src_h = self.0.height;
        let src_stride = self.0.stride;
        let src = &self.0.bgra;

        if src_w == w && src_h == h {
            for row in 0..h {
                let srow = &src[row * src_stride..row * src_stride + w * 4];
                let yrow = &mut y_plane[row * w..(row + 1) * w];
                for x in 0..w {
                    let px = x * 4;
                    let b = srow[px] as i32;
                    let g = srow[px + 1] as i32;
                    let r = srow[px + 2] as i32;
                    // BT.709 limited-range luma: Y = 16 + (47*R + 157*G + 16*B + 128) >> 8
                    yrow[x] = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16).clamp(16, 235) as u8;
                }
            }
            for row in (0..h).step_by(2) {
                let s0 = &src[row * src_stride..row * src_stride + w * 4];
                let s1 = &src[(row + 1) * src_stride..(row + 1) * src_stride + w * 4];
                let uvrow = &mut uv_plane[(row / 2) * w..(row / 2 + 1) * w];
                for x in (0..w).step_by(2) {
                    let p0 = x * 4;
                    let p1 = p0 + 4;
                    let b = (s0[p0] as i32 + s0[p1] as i32 + s1[p0] as i32 + s1[p1] as i32 + 2) >> 2;
                    let g = (s0[p0 + 1] as i32 + s0[p1 + 1] as i32 + s1[p0 + 1] as i32 + s1[p1 + 1] as i32 + 2) >> 2;
                    let r = (s0[p0 + 2] as i32 + s0[p1 + 2] as i32 + s1[p0 + 2] as i32 + s1[p1 + 2] as i32 + 2) >> 2;
                    // BT.709 limited-range chroma
                    let u = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
                    let v = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
                    uvrow[x] = u;
                    uvrow[x + 1] = v;
                }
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
                    yrow[x] = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16).clamp(16, 235) as u8;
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
                    let u = (((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
                    let v = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128).clamp(16, 240) as u8;
                    uvrow[x] = u;
                    uvrow[x + 1] = v;
                }
            }
        }
        out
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
