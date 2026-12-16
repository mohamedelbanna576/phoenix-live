//! Windows native platform layer for Phoenix Live (Win32, GDI, DWM, DXGI, WASAPI, Media Foundation).

pub mod aac;
pub mod audio_win;
pub mod cg;
pub mod cv;
pub mod d3d_compositor;
pub mod d3d_device;
pub mod fs;
pub mod gpu_win;
pub mod input;
pub mod locale;
pub mod media_win;
pub mod process;
pub mod window;
mod video_gpu;
pub mod wgc;

pub mod web_overlay;
