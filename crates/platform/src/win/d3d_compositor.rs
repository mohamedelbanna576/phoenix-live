//! Native Direct3D 11 HLSL GPU compositor for Phoenix Live on Windows.
//!
//! Composites BGRA, CPU NV12, GPU DXVA NV12, GPU BGRA, and solid-color layers
//! directly on the shared studio `ID3D11Device` with:
//! - Hardware bilinear and 4x4 separable Lanczos-2 downscale filtering
//! - Exact UV crop clamping, rotation, horizontal/vertical flip, opacity
//! - Anti-aliased rounded-rect/circle masks, borders, and drop shadows
//! - Per-source GPU video filters (color correction, chroma/color/luma key, sharpen)
//! - GPU transitions (Fade, Fade to Black, Swipe, Slide, Luma Wipe)
//! - Static texture caching (images/text upload once) + dynamic streaming pools
//! - Pooled BGRA8 render targets and pooled GPU-downscaled preview readback

use super::cv::{BytesPool, ColorMatrix, GpuTexturePool, PixelBacking, PixelBuffer};
use super::d3d_device::D3dStudioDevice;
use anyhow::{Context, Result, anyhow, ensure};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_READ,
    D3D11_CPU_ACCESS_WRITE, D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_MAP_READ, D3D11_MAP_WRITE_DISCARD, D3D11_MAPPED_SUBRESOURCE, D3D11_RASTERIZER_DESC,
    D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SAMPLER_DESC, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_DYNAMIC,
    D3D11_USAGE_IMMUTABLE, D3D11_USAGE_STAGING, D3D11_VIEWPORT, ID3D11BlendState, ID3D11Buffer,
    ID3D11PixelShader, ID3D11RasterizerState, ID3D11RenderTargetView, ID3D11SamplerState,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_R8G8_UNORM,
    DXGI_SAMPLE_DESC,
};
use windows::core::{PCSTR, s};

/// Per-source GPU filter parameters (identity defaults = zero overhead bypass in shader).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GpuLayerFilters {
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub gamma: f32,
    pub hue_deg: f32,
    pub sharpen: f32,
    pub key_mode: u32, // 0 = none, 1 = chroma, 2 = color, 3 = luma
    pub key_rgb: u32,
    pub key_similarity: f32,
    pub key_smoothness: f32,
    pub key_spill: f32,
    pub luma_min: f32,
    pub luma_max: f32,
}

impl Default for GpuLayerFilters {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            gamma: 1.0,
            hue_deg: 0.0,
            sharpen: 0.0,
            key_mode: 0,
            key_rgb: 0x00B140,
            key_similarity: 0.35,
            key_smoothness: 0.08,
            key_spill: 0.10,
            luma_min: 0.0,
            luma_max: 1.0,
        }
    }
}

impl GpuLayerFilters {
    pub fn has_color_fx(&self) -> bool {
        self.brightness.abs() > 0.001
            || (self.contrast - 1.0).abs() > 0.001
            || (self.saturation - 1.0).abs() > 0.001
            || (self.gamma - 1.0).abs() > 0.001
            || self.hue_deg.abs() > 0.01
    }
}

/// Shape, border, and drop shadow specification for a layer in canvas pixel units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GpuLayerShape {
    pub radius: f32,
    pub border_width: f32,
    pub border_rgb: u32,
    pub shadow: bool,
}

/// Content backing a single GPU compositor layer.
pub enum GpuLayerSource<'a> {
    Color(u32),
    Frame(&'a PixelBuffer),
}

/// A single scene layer submitted to `D3dCompositor`.
pub struct GpuLayer<'a> {
    pub source: GpuLayerSource<'a>,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub opacity: f32,
    pub region: [f32; 4],
    pub rotation_deg: f32,
    pub flip_h: bool,
    pub flip_v: bool,
    pub shape: Option<GpuLayerShape>,
    pub filters: GpuLayerFilters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuTransitionKind {
    Fade,
    FadeToBlack,
    SwipeLeft,
    SwipeRight,
    SlideLeft,
    SlideRight,
    LumaWipe,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct LayerCb {
    /// [center_x_px, center_y_px, half_w_px, half_h_px]
    rect: [f32; 4],
    /// [r, g, b, opacity]
    color: [f32; 4],
    /// [u0, v0, u1, v1]
    region: [f32; 4],
    /// [shape_w_px, shape_h_px, corner_radius_px, border_width_px]
    shape: [f32; 4],
    /// [border_r, border_g, border_b, shadow_blur_px]
    border_shadow: [f32; 4],
    /// [tex_w, tex_h, rt_w, rt_h]
    dims: [f32; 4],
    /// [y_offset, y_scale, c_scale, matrix_id (0=709, 1=601, 2=2020)]
    yuv: [f32; 4],
    /// [source_mode (0=color,1=bgra,2=nv12), opaque_src, shape_enabled, shadow_pass]
    modes: [u32; 4],
    /// [cos_rot, sin_rot, flip_h, flip_v]
    transform: [f32; 4],
    /// [brightness, contrast, saturation, gamma]
    color_fx: [f32; 4],
    /// [hue_rad, sharpen, has_color_fx, crop_clamped]
    color_fx2: [f32; 4],
    /// [key_mode, key_r_or_cb, key_g_or_cr, key_b_or_luma_min]
    key1: [f32; 4],
    /// [similarity, smoothness, spill_reduction, luma_max]
    key2: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct TransitionCb {
    /// [progress, kind (0=fade,1=ftb,2=swipe_l,3=swipe_r,4=slide_l,5=slide_r,6=luma), has_second, feather]
    params: [f32; 4],
}

const HLSL_SOURCE: &str = r#"
cbuffer LayerCb : register(b0) {
    float4 u_rect;
    float4 u_color;
    float4 u_region;
    float4 u_shape;
    float4 u_border_shadow;
    float4 u_dims;
    float4 u_yuv;
    uint4  u_modes;
    float4 u_transform;
    float4 u_color_fx;
    float4 u_color_fx2;
    float4 u_key1;
    float4 u_key2;
};

struct VsOut {
    float4 pos   : SV_Position;
    float2 uv    : TEXCOORD0;
    float2 local : TEXCOORD1;
};

VsOut layer_vs(uint vid : SV_VertexID) {
    static const float2 unit[6] = {
        float2(0.0, 0.0), float2(1.0, 0.0), float2(0.0, 1.0),
        float2(1.0, 0.0), float2(1.0, 1.0), float2(0.0, 1.0),
    };
    float2 p = unit[vid];
    float2 offset = (p - 0.5) * (u_rect.zw * 2.0);
    float2 rot = float2(
        offset.x * u_transform.x - offset.y * u_transform.y,
        offset.x * u_transform.y + offset.y * u_transform.x
    );
    float2 px = u_rect.xy + rot;
    float2 ndc = float2(
        (px.x / max(u_dims.z, 1.0)) * 2.0 - 1.0,
        1.0 - (px.y / max(u_dims.w, 1.0)) * 2.0
    );
    float2 fp = float2(
        u_transform.z > 0.5 ? (1.0 - p.x) : p.x,
        u_transform.w > 0.5 ? (1.0 - p.y) : p.y
    );
    VsOut o;
    o.pos = float4(ndc, 0.0, 1.0);
    o.uv = lerp(u_region.xy, u_region.zw, fp);
    o.local = p;
    return o;
}

Texture2D tex0 : register(t0);
Texture2D tex1 : register(t1);
SamplerState smp : register(s0);

float2 clamp_uv(float2 uv, float2 tex_size) {
    if (u_color_fx2.w < 0.5) return uv;
    float2 half_px = 0.5 / max(tex_size, float2(1.0, 1.0));
    float2 mid = (u_region.xy + u_region.zw) * 0.5;
    float2 lo = min(u_region.xy + half_px, mid);
    float2 hi = max(u_region.zw - half_px, mid);
    return clamp(uv, lo, hi);
}

float4 sample_filtered(Texture2D t, float2 uv, float2 tex_size) {
    float2 dst_size = max(u_shape.xy, float2(1.0, 1.0));
    float2 dst_step = (u_region.zw - u_region.xy) / dst_size;
    float2 scale = dst_step * tex_size;
    if (max(scale.x, scale.y) <= 1.25 || max(scale.x, scale.y) > 4.5) {
        return t.Sample(smp, clamp_uv(uv, tex_size));
    }
    static const float off[4] = { -1.25, -0.4167, 0.4167, 1.25 };
    static const float w[4]   = { -0.0704, 0.5704, 0.5704, -0.0704 };
    float4 sum = float4(0.0, 0.0, 0.0, 0.0);
    [unroll]
    for (int j = 0; j < 4; j++) {
        float4 row = float4(0.0, 0.0, 0.0, 0.0);
        [unroll]
        for (int i = 0; i < 4; i++) {
            float2 p = clamp_uv(uv + float2(off[i], off[j]) * dst_step, tex_size);
            row += t.Sample(smp, p) * w[i];
        }
        sum += row * w[j];
    }
    return saturate(sum);
}

float3 decode_nv12(float y_raw, float2 uv_raw) {
    float y = (y_raw - u_yuv.x) * u_yuv.y;
    float c_center = (u_yuv.x > 0.001) ? (128.0 / 255.0) : 0.5;
    float2 c = (uv_raw - c_center) * u_yuv.z;
    if (u_yuv.w < 0.5) {
        // BT.709
        return saturate(float3(
            y + 1.5748 * c.y,
            y - 0.187324 * c.x - 0.468124 * c.y,
            y + 1.8556 * c.x
        ));
    } else if (u_yuv.w < 1.5) {
        // BT.601
        return saturate(float3(
            y + 1.402 * c.y,
            y - 0.344136 * c.x - 0.714136 * c.y,
            y + 1.772 * c.x
        ));
    } else {
        // BT.2020
        return saturate(float3(
            y + 1.4746 * c.y,
            y - 0.164553 * c.x - 0.571353 * c.y,
            y + 1.8814 * c.x
        ));
    }
}

float3 apply_color_fx(float3 rgb) {
    // Gamma
    float g = max(u_color_fx.w, 0.05);
    if (abs(g - 1.0) > 0.001) {
        rgb = pow(max(rgb, 0.0), 1.0 / g);
    }
    // Contrast + Brightness
    rgb = (rgb - 0.5) * u_color_fx.y + 0.5 + u_color_fx.x;
    // Saturation
    float luma = dot(rgb, float3(0.2126, 0.7152, 0.0722));
    rgb = lerp(float3(luma, luma, luma), rgb, u_color_fx.z);
    // Hue rotation (Rodrigues around (1,1,1)/sqrt(3))
    float angle = u_color_fx2.x;
    if (abs(angle) > 0.0005) {
        float cs = cos(angle);
        float sn = sin(angle);
        float3 k = float3(0.57735027, 0.57735027, 0.57735027);
        rgb = rgb * cs + cross(k, rgb) * sn + k * dot(k, rgb) * (1.0 - cs);
    }
    return saturate(rgb);
}

void apply_keying(inout float3 rgb, inout float alpha) {
    float mode = u_key1.x;
    if (mode < 0.5) return;
    float sim = max(u_key2.x, 0.001);
    float smooth = max(u_key2.y, 0.001);
    if (mode < 1.5) {
        // Chroma key in CbCr space
        float y = dot(rgb, float3(0.2126, 0.7152, 0.0722));
        float2 cbcr = float2((rgb.b - y) / 1.8556, (rgb.r - y) / 1.5748);
        float dist = distance(cbcr, u_key1.yz);
        float mask = smoothstep(sim, sim + smooth, dist);
        alpha *= mask;
        float spill = u_key2.z;
        if (spill > 0.001) {
            float spill_factor = 1.0 - smoothstep(sim, sim + smooth + spill, dist);
            rgb = lerp(rgb, float3(y, y, y), spill_factor * 0.85);
        }
    } else if (mode < 2.5) {
        // Color key in RGB space
        float dist = distance(rgb, u_key1.yzw);
        alpha *= smoothstep(sim, sim + smooth, dist);
    } else {
        // Luma key
        float y = dot(rgb, float3(0.2126, 0.7152, 0.0722));
        float lo = smoothstep(u_key1.w - smooth, u_key1.w + smooth, y);
        float hi = u_key2.w >= 1.0 ? 1.0 : 1.0 - smoothstep(u_key2.w - smooth, u_key2.w + smooth, y);
        alpha *= lo * hi;
    }
}

float rounded_box(float2 p, float2 half_size, float r) {
    r = clamp(r, 0.0, min(half_size.x, half_size.y));
    float2 q = abs(p) - half_size + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float4 layer_ps(VsOut inp) : SV_Target {
    float opacity = u_color.w;

    // Soft drop shadow pass
    if (u_modes.w == 1u) {
        float2 p = (inp.local - 0.5) * (u_rect.zw * 2.0);
        float d = rounded_box(p, u_shape.xy * 0.5, u_shape.z);
        float blur = max(u_border_shadow.w, 0.5);
        float a = (1.0 - smoothstep(-blur, blur, d)) * 0.35 * opacity;
        return float4(0.0, 0.0, 0.0, a);
    }

    float3 rgb;
    float alpha;
    if (u_modes.x == 0u) {
        rgb = u_color.rgb;
        alpha = 1.0;
    } else if (u_modes.x == 1u) {
        float4 c = sample_filtered(tex0, inp.uv, u_dims.xy);
        if (u_color_fx2.y > 0.001) {
            float2 step = 1.0 / max(u_dims.xy, float2(1.0, 1.0));
            float3 n = tex0.Sample(smp, clamp_uv(inp.uv + float2(0.0, -step.y), u_dims.xy)).rgb;
            float3 s = tex0.Sample(smp, clamp_uv(inp.uv + float2(0.0,  step.y), u_dims.xy)).rgb;
            float3 e = tex0.Sample(smp, clamp_uv(inp.uv + float2( step.x, 0.0), u_dims.xy)).rgb;
            float3 w = tex0.Sample(smp, clamp_uv(inp.uv + float2(-step.x, 0.0), u_dims.xy)).rgb;
            float3 blur = (n + s + e + w) * 0.25;
            c.rgb = saturate(c.rgb + (c.rgb - blur) * (u_color_fx2.y * 2.0));
        }
        rgb = c.rgb;
        alpha = (u_modes.y != 0u) ? 1.0 : c.a;
    } else {
        float y = sample_filtered(tex0, inp.uv, u_dims.xy).r;
        float2 uv_sz = max(u_dims.xy * 0.5, float2(1.0, 1.0));
        float2 uv = sample_filtered(tex1, inp.uv, uv_sz).rg;
        rgb = decode_nv12(y, uv);
        if (u_color_fx2.y > 0.001) {
            float2 step = 1.0 / max(u_dims.xy, float2(1.0, 1.0));
            float yn = tex0.Sample(smp, clamp_uv(inp.uv + float2(0.0, -step.y), u_dims.xy)).r;
            float ys = tex0.Sample(smp, clamp_uv(inp.uv + float2(0.0,  step.y), u_dims.xy)).r;
            float ye = tex0.Sample(smp, clamp_uv(inp.uv + float2( step.x, 0.0), u_dims.xy)).r;
            float yw = tex0.Sample(smp, clamp_uv(inp.uv + float2(-step.x, 0.0), u_dims.xy)).r;
            float dy = (y - (yn + ys + ye + yw) * 0.25) * u_yuv.y * (u_color_fx2.y * 2.0);
            rgb = saturate(rgb + float3(dy, dy, dy));
        }
        alpha = 1.0;
    }

    if (u_color_fx2.z > 0.5) {
        rgb = apply_color_fx(rgb);
    }
    apply_keying(rgb, alpha);

    // Premultiply content before applying shape / AA border
    float a = alpha * opacity;
    float3 premul = rgb * a;

    if (u_modes.z != 0u) {
        float2 p = (inp.local - 0.5) * u_shape.xy;
        float d = rounded_box(p, u_shape.xy * 0.5, u_shape.z);
        float outer = saturate(0.5 - d);
        float bw = u_shape.w;
        if (bw > 0.0) {
            float inner = saturate(0.5 - (d + bw));
            float ring = saturate(outer - inner);
            float3 b_rgb = u_border_shadow.rgb * (ring * opacity);
            premul = premul * inner + b_rgb;
            a = a * inner + ring * opacity;
        } else {
            premul *= outer;
            a *= outer;
        }
    }

    return float4(premul, a);
}

cbuffer TransitionCb : register(b0) {
    float4 t_params; // [progress, kind, has_second, feather]
};

struct FsOut {
    float4 pos : SV_Position;
    float2 uv  : TEXCOORD0;
};

FsOut fullscreen_vs(uint vid : SV_VertexID) {
    static const float2 unit[6] = {
        float2(0.0, 0.0), float2(1.0, 0.0), float2(0.0, 1.0),
        float2(1.0, 0.0), float2(1.0, 1.0), float2(0.0, 1.0),
    };
    float2 p = unit[vid];
    FsOut o;
    o.pos = float4(p.x * 2.0 - 1.0, 1.0 - p.y * 2.0, 0.0, 1.0);
    o.uv = p;
    return o;
}

float4 transition_ps(FsOut inp) : SV_Target {
    float t = saturate(t_params.x);
    int kind = (int)(t_params.y + 0.5);
    float has_b = t_params.z;
    float feather = max(t_params.w, 0.002);

    float4 a = tex0.Sample(smp, inp.uv);
    if (has_b < 0.5 || kind == 1) {
        // Fade to black (t is opacity)
        return float4(a.rgb * t, 1.0);
    }
    if (kind == 0) {
        // Cross fade
        float4 b = tex1.Sample(smp, inp.uv);
        return float4(lerp(a.rgb, b.rgb, t), 1.0);
    }
    if (kind == 2 || kind == 3) {
        // Swipe left / right
        float4 b = tex1.Sample(smp, inp.uv);
        float coord = (kind == 2) ? (1.0 - inp.uv.x) : inp.uv.x;
        float edge = t * (1.0 + 2.0 * feather) - feather;
        float m = 1.0 - smoothstep(edge - feather, edge + feather, coord);
        return float4(lerp(a.rgb, b.rgb, m), 1.0);
    }
    if (kind == 4 || kind == 5) {
        // Slide left / right
        float dir = (kind == 4) ? 1.0 : -1.0;
        float2 uv_a = inp.uv + float2(dir * t, 0.0);
        float2 uv_b = inp.uv + float2(dir * (t - 1.0), 0.0);
        bool in_b = (uv_b.x >= 0.0 && uv_b.x <= 1.0);
        float4 c = in_b ? tex1.Sample(smp, uv_b) : tex0.Sample(smp, saturate(uv_a));
        return float4(c.rgb, 1.0);
    }
    // Luma wipe (kind == 6)
    float4 b = tex1.Sample(smp, inp.uv);
    float luma = dot(a.rgb, float3(0.2126, 0.7152, 0.0722));
    float edge = t * (1.0 + feather * 2.0) - feather;
    float m = 1.0 - smoothstep(edge - feather, edge + feather, luma);
    return float4(lerp(a.rgb, b.rgb, m), 1.0);
}
"#;

struct StaticTexture {
    _tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
    last_used: u64,
}

struct DynamicBgraSlot {
    tex: ID3D11Texture2D,
    srv: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
    last_id: u64,
}

struct DynamicNv12Slot {
    y_tex: ID3D11Texture2D,
    y_srv: ID3D11ShaderResourceView,
    uv_tex: ID3D11Texture2D,
    uv_srv: ID3D11ShaderResourceView,
    width: u32,
    height: u32,
    last_id: u64,
}

struct PreviewStage {
    width: u32,
    height: u32,
    rt: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    /// Double-buffered async staging ring so steady-state preview readback never stalls the GPU.
    staging: [ID3D11Texture2D; 2],
    write_ix: usize,
    primed: bool,
}

/// Hardware Direct3D 11 scene compositor bound to the shared `D3dStudioDevice`.
pub struct D3dCompositor {
    studio: Arc<D3dStudioDevice>,
    layer_vs: ID3D11VertexShader,
    layer_ps: ID3D11PixelShader,
    fullscreen_vs: ID3D11VertexShader,
    transition_ps: ID3D11PixelShader,
    layer_cb: ID3D11Buffer,
    transition_cb: ID3D11Buffer,
    sampler: ID3D11SamplerState,
    blend_alpha: ID3D11BlendState,
    blend_replace: ID3D11BlendState,
    rasterizer: ID3D11RasterizerState,
    rt_pool: Arc<GpuTexturePool>,
    static_cache: HashMap<u64, StaticTexture>,
    seen_cpu_ids: HashSet<u64>,
    dynamic_bgra: Vec<DynamicBgraSlot>,
    dynamic_nv12: Vec<DynamicNv12Slot>,
    preview_stage: Option<PreviewStage>,
    preview_bytes: Arc<BytesPool>,
    frame_seq: u64,
}

// SAFETY: `D3dCompositor` is owned exclusively by one compositor thread (or behind `&mut self`),
// and all D3D11 immediate-context sequences acquire `studio.lock_context()`.
unsafe impl Send for D3dCompositor {}

impl D3dCompositor {
    pub fn new(studio: Arc<D3dStudioDevice>) -> Result<Self> {
        let dev = studio.device();
        // SAFETY: Compiles embedded HLSL shaders and creates D3D11 pipeline state objects.
        unsafe {
            let lvs_blob = compile_shader("layer_vs", s!("vs_4_0"))?;
            let lps_blob = compile_shader("layer_ps", s!("ps_4_0"))?;
            let fvs_blob = compile_shader("fullscreen_vs", s!("vs_4_0"))?;
            let tps_blob = compile_shader("transition_ps", s!("ps_4_0"))?;

            let mut layer_vs = None;
            dev.CreateVertexShader(blob_bytes(&lvs_blob), None, Some(&mut layer_vs))
                .context("CreateVertexShader(layer_vs)")?;
            let mut layer_ps = None;
            dev.CreatePixelShader(blob_bytes(&lps_blob), None, Some(&mut layer_ps))
                .context("CreatePixelShader(layer_ps)")?;
            let mut fullscreen_vs = None;
            dev.CreateVertexShader(blob_bytes(&fvs_blob), None, Some(&mut fullscreen_vs))
                .context("CreateVertexShader(fullscreen_vs)")?;
            let mut transition_ps = None;
            dev.CreatePixelShader(blob_bytes(&tps_blob), None, Some(&mut transition_ps))
                .context("CreatePixelShader(transition_ps)")?;

            let layer_cb = create_dynamic_cb(dev, size_of::<LayerCb>() as u32)?;
            let transition_cb = create_dynamic_cb(dev, size_of::<TransitionCb>() as u32)?;

            let sampler_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            let mut sampler = None;
            dev.CreateSamplerState(&sampler_desc, Some(&mut sampler))
                .context("CreateSamplerState")?;

            let mut rt_blend = D3D11_RENDER_TARGET_BLEND_DESC::default();
            rt_blend.BlendEnable = true.into();
            rt_blend.SrcBlend = D3D11_BLEND_ONE;
            rt_blend.DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
            rt_blend.BlendOp = D3D11_BLEND_OP_ADD;
            rt_blend.SrcBlendAlpha = D3D11_BLEND_ONE;
            rt_blend.DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
            rt_blend.BlendOpAlpha = D3D11_BLEND_OP_ADD;
            rt_blend.RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = rt_blend;
            let mut blend_alpha = None;
            dev.CreateBlendState(&blend_desc, Some(&mut blend_alpha))
                .context("CreateBlendState(alpha)")?;

            let mut rep_rt = D3D11_RENDER_TARGET_BLEND_DESC::default();
            rep_rt.BlendEnable = false.into();
            rep_rt.RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let mut rep_desc = D3D11_BLEND_DESC::default();
            rep_desc.RenderTarget[0] = rep_rt;
            let mut blend_replace = None;
            dev.CreateBlendState(&rep_desc, Some(&mut blend_replace))
                .context("CreateBlendState(replace)")?;

            let rast_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: false.into(),
                ..Default::default()
            };
            let mut rasterizer = None;
            dev.CreateRasterizerState(&rast_desc, Some(&mut rasterizer))
                .context("CreateRasterizerState")?;

            Ok(Self {
                studio,
                layer_vs: layer_vs.context("missing layer_vs")?,
                layer_ps: layer_ps.context("missing layer_ps")?,
                fullscreen_vs: fullscreen_vs.context("missing fullscreen_vs")?,
                transition_ps: transition_ps.context("missing transition_ps")?,
                layer_cb,
                transition_cb,
                sampler: sampler.context("missing sampler")?,
                blend_alpha: blend_alpha.context("missing blend_alpha")?,
                blend_replace: blend_replace.context("missing blend_replace")?,
                rasterizer: rasterizer.context("missing rasterizer")?,
                rt_pool: GpuTexturePool::new(8),
                static_cache: HashMap::new(),
                seen_cpu_ids: HashSet::new(),
                dynamic_bgra: Vec::new(),
                dynamic_nv12: Vec::new(),
                preview_stage: None,
                preview_bytes: BytesPool::new(4),
                frame_seq: 0,
            })
        }
    }

    pub fn studio(&self) -> &Arc<D3dStudioDevice> {
        &self.studio
    }

    pub fn adapter_name(&self) -> &str {
        self.studio.adapter_name()
    }

    pub fn is_device_removed(&self) -> bool {
        self.studio.is_device_removed()
    }

    pub fn release_pools(&mut self) {
        self.rt_pool.clear();
        self.static_cache.clear();
        self.seen_cpu_ids.clear();
        self.dynamic_bgra.clear();
        self.dynamic_nv12.clear();
        self.preview_stage = None;
    }

    /// Renders `layers` into a GPU-resident `PixelBuffer` (`GpuBgra`) at `out_size`,
    /// and optionally produces a GPU-downscaled CPU-readable preview `PixelBuffer` at `preview_size`.
    pub fn render_program(
        &mut self,
        layers: &[GpuLayer<'_>],
        canvas: (u32, u32),
        out_size: (u32, u32),
        preview_size: Option<(u32, u32)>,
    ) -> Result<(PixelBuffer, Option<PixelBuffer>)> {
        ensure!(!self.studio.is_device_removed(), "D3D11 device removed");
        let (ow, oh) = ((out_size.0.max(2) & !1), (out_size.1.max(2) & !1));
        // Keep the captured surface alive through encoding. A single, unmodified
        // fullscreen BGRA source is already in the exact format the encoder needs.
        let program = if let [layer] = layers
            && let GpuLayerSource::Frame(frame) = &layer.source
            && canvas == (ow, oh)
            && layer.x == 0.0 && layer.y == 0.0
            && layer.w == ow as f32 && layer.h == oh as f32
            && layer.opacity == 1.0 && layer.region == [0.0, 0.0, 1.0, 1.0]
            && layer.rotation_deg == 0.0 && !layer.flip_h && !layer.flip_v
            && layer.shape.is_none() && !layer.filters.has_color_fx()
            && layer.filters.sharpen == 0.0 && layer.filters.key_mode == 0
            && frame.is_opaque() && (frame.width(), frame.height()) == (ow as usize, oh as usize)
            && frame.gpu_bgra().is_some_and(|tex| tex.device().same_device(&self.studio))
        {
            (*frame).clone()
        } else {
            let rt = self.rt_pool.acquire_bgra_rt(&self.studio, ow, oh)?;
            self.draw_layers_into(rt.rtv().context("missing RTV")?, layers, canvas, (ow, oh))?;
            PixelBuffer::new_gpu_bgra(rt, true)
        };
        let preview = match preview_size {
            Some((pw, ph)) => Some(self.downscale_to_cpu_preview_mode(&program, pw, ph, false)?),
            None => None,
        };
        Ok((program, preview))
    }

    /// Renders `layers` directly at preview resolution into a pooled CPU BGRA `PixelBuffer`
    /// (used when previewing without an active streaming/recording encoder).
    pub fn render_preview_only(
        &mut self,
        layers: &[GpuLayer<'_>],
        canvas: (u32, u32),
        preview_size: (u32, u32),
    ) -> Result<PixelBuffer> {
        ensure!(!self.studio.is_device_removed(), "D3D11 device removed");
        let (pw, ph) = ((preview_size.0.max(2) & !1), (preview_size.1.max(2) & !1));
        self.ensure_preview_stage(pw, ph)?;
        let rtv = self.preview_stage.as_ref().unwrap().rtv.clone();
        self.draw_layers_into(&rtv, layers, canvas, (pw, ph))?;
        self.readback_preview_stage(cfg!(test))
    }

    /// GPU-downscales an existing GPU-resident (or CPU) `PixelBuffer` into a pooled CPU BGRA preview.
    pub fn downscale_to_cpu_preview(
        &mut self,
        source: &PixelBuffer,
        pw: u32,
        ph: u32,
    ) -> Result<PixelBuffer> {
        self.downscale_to_cpu_preview_mode(source, pw, ph, true)
    }

    fn downscale_to_cpu_preview_mode(
        &mut self,
        source: &PixelBuffer,
        pw: u32,
        ph: u32,
        sync: bool,
    ) -> Result<PixelBuffer> {
        ensure!(!self.studio.is_device_removed(), "D3D11 device removed");
        let (pw, ph) = ((pw.max(2) & !1), (ph.max(2) & !1));
        self.ensure_preview_stage(pw, ph)?;
        let rtv = self.preview_stage.as_ref().unwrap().rtv.clone();
        let layer = GpuLayer {
            source: GpuLayerSource::Frame(source),
            x: 0.0,
            y: 0.0,
            w: pw as f32,
            h: ph as f32,
            opacity: 1.0,
            region: [0.0, 0.0, 1.0, 1.0],
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            shape: None,
            filters: GpuLayerFilters::default(),
        };
        self.draw_layers_into(&rtv, &[layer], (pw, ph), (pw, ph))?;
        self.readback_preview_stage(sync || cfg!(test))
    }

    /// GPU-accelerated scene transition (Cut/Fade/FadeToBlack/Swipe/Slide/LumaWipe).
    pub fn render_transition(
        &mut self,
        first: &[GpuLayer<'_>],
        second: Option<&[GpuLayer<'_>]>,
        progress: f32,
        kind: GpuTransitionKind,
        canvas: (u32, u32),
        out_size: (u32, u32),
        preview_size: Option<(u32, u32)>,
        cpu_only: bool,
    ) -> Result<(PixelBuffer, Option<PixelBuffer>)> {
        ensure!(!self.studio.is_device_removed(), "D3D11 device removed");
        let (ow, oh) = ((out_size.0.max(2) & !1), (out_size.1.max(2) & !1));
        let rt_a = self.rt_pool.acquire_bgra_rt(&self.studio, ow, oh)?;
        self.draw_layers_into(rt_a.rtv().context("missing RTV A")?, first, canvas, (ow, oh))?;
        let rt_b = if let Some(sec) = second {
            let b = self.rt_pool.acquire_bgra_rt(&self.studio, ow, oh)?;
            self.draw_layers_into(b.rtv().context("missing RTV B")?, sec, canvas, (ow, oh))?;
            Some(b)
        } else {
            None
        };

        let kind_id = match kind {
            GpuTransitionKind::Fade => 0.0,
            GpuTransitionKind::FadeToBlack => 1.0,
            GpuTransitionKind::SwipeLeft => 2.0,
            GpuTransitionKind::SwipeRight => 3.0,
            GpuTransitionKind::SlideLeft => 4.0,
            GpuTransitionKind::SlideRight => 5.0,
            GpuTransitionKind::LumaWipe => 6.0,
        };
        let cb = TransitionCb {
            params: [
                progress.clamp(0.0, 1.0),
                kind_id,
                if rt_b.is_some() { 1.0 } else { 0.0 },
                0.04,
            ],
        };

        if cpu_only {
            self.ensure_preview_stage(ow, oh)?;
            let rtv = self.preview_stage.as_ref().unwrap().rtv.clone();
            self.draw_transition_into(&rtv, &rt_a, rt_b.as_ref(), &cb, (ow, oh))?;
            let frame = self.readback_preview_stage(true)?;
            return Ok((frame, None));
        }

        let rt_out = self.rt_pool.acquire_bgra_rt(&self.studio, ow, oh)?;
        self.draw_transition_into(
            rt_out.rtv().context("missing RTV out")?,
            &rt_a,
            rt_b.as_ref(),
            &cb,
            (ow, oh),
        )?;
        let program = PixelBuffer::new_gpu_bgra(rt_out, true);
        let preview = match preview_size {
            Some((pw, ph)) => Some(self.downscale_to_cpu_preview(&program, pw, ph)?),
            None => None,
        };
        Ok((program, preview))
    }

    fn draw_transition_into(
        &mut self,
        rtv: &ID3D11RenderTargetView,
        rt_a: &super::cv::GpuTexture,
        rt_b: Option<&super::cv::GpuTexture>,
        cb: &TransitionCb,
        size: (u32, u32),
    ) -> Result<()> {
        let ctx = self.studio.context();
        let _guard = self.studio.lock_context();
        // SAFETY: Immediate context is lock-guarded; all shaders, buffers, and views belong to `self.studio`.
        unsafe {
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: size.0 as f32,
                Height: size.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            ctx.RSSetViewports(Some(&[vp]));
            ctx.RSSetState(&self.rasterizer);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.OMSetBlendState(&self.blend_replace, None, 0xFFFF_FFFF);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.IASetInputLayout(None);
            ctx.VSSetShader(&self.fullscreen_vs, None);
            ctx.PSSetShader(&self.transition_ps, None);
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(&self.transition_cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
            std::ptr::copy_nonoverlapping(cb as *const TransitionCb, mapped.pData.cast(), 1);
            ctx.Unmap(&self.transition_cb, 0);
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.transition_cb.clone())]));

            let srvs = [rt_a.srv0().cloned(), rt_b.and_then(|b| b.srv0().cloned())];
            ctx.PSSetShaderResources(0, Some(&srvs));
            ctx.Draw(6, 0);

            // Unbind RTV and SRVs to prevent D3D11 hazard warnings on subsequent passes.
            ctx.PSSetShaderResources(0, Some(&[None, None]));
            ctx.OMSetRenderTargets(Some(&[None]), None);
        }
        Ok(())
    }

    fn draw_layers_into(
        &mut self,
        rtv: &ID3D11RenderTargetView,
        layers: &[GpuLayer<'_>],
        canvas: (u32, u32),
        out_size: (u32, u32),
    ) -> Result<()> {
        self.frame_seq = self.frame_seq.wrapping_add(1);
        let seq = self.frame_seq;
        let sx = out_size.0 as f32 / canvas.0.max(1) as f32;
        let sy = out_size.1 as f32 / canvas.1.max(1) as f32;
        let scale_min = sx.min(sy);

        let mut next_dyn_bgra = 0usize;
        let mut next_dyn_nv12 = 0usize;
        let mut frame_cpu_ids = HashSet::new();

        // Prepare GPU textures/SRVs for all layers before locking the draw pass.
        struct PreparedLayer {
            srv0: Option<ID3D11ShaderResourceView>,
            srv1: Option<ID3D11ShaderResourceView>,
            cb: LayerCb,
            shadow_cb: Option<LayerCb>,
        }
        let mut prepared = Vec::with_capacity(layers.len());

        for layer in layers {
            if layer.w <= 0.0 || layer.h <= 0.0 || layer.opacity <= 0.001 {
                continue;
            }
            let x = layer.x * sx;
            let y = layer.y * sy;
            let w = layer.w * sx;
            let h = layer.h * sy;
            let (srv0, srv1, tex_w, tex_h, source_mode, opaque_src, yuv, solid_rgb) =
                match &layer.source {
                    GpuLayerSource::Color(rgb) => (
                        None,
                        None,
                        w.max(1.0),
                        h.max(1.0),
                        0u32,
                        1u32,
                        [0.0; 4],
                        rgb_to_f32(*rgb),
                    ),
                    GpuLayerSource::Frame(buf) => {
                        let resolved = self.resolve_frame_srvs(
                            buf,
                            seq,
                            &mut next_dyn_bgra,
                            &mut next_dyn_nv12,
                            &mut frame_cpu_ids,
                        )?;
                        (
                            resolved.srv0,
                            resolved.srv1,
                            resolved.tex_w,
                            resolved.tex_h,
                            resolved.mode,
                            u32::from(buf.is_opaque()),
                            resolved.yuv,
                            [1.0, 1.0, 1.0],
                        )
                    }
                };

            let rot_rad = layer.rotation_deg.to_radians();
            let (sin_r, cos_r) = rot_rad.sin_cos();
            let shape = layer.shape.unwrap_or_default();
            let radius = (shape.radius * scale_min).min(w.min(h) * 0.5).max(0.0);
            let border = (shape.border_width * scale_min).max(0.0);
            let has_shape = layer.shape.is_some() && (radius > 0.25 || border > 0.25);
            let border_rgb = rgb_to_f32(shape.border_rgb);
            let crop_clamped = layer.region != [0.0, 0.0, 1.0, 1.0];

            let f = &layer.filters;
            let key_r = ((f.key_rgb >> 16) & 0xFF) as f32 / 255.0;
            let key_g = ((f.key_rgb >> 8) & 0xFF) as f32 / 255.0;
            let key_b = (f.key_rgb & 0xFF) as f32 / 255.0;
            let key1 = match f.key_mode {
                1 => {
                    let ky = 0.2126 * key_r + 0.7152 * key_g + 0.0722 * key_b;
                    let kcb = (key_b - ky) / 1.8556;
                    let kcr = (key_r - ky) / 1.5748;
                    [1.0, kcb, kcr, 0.0]
                }
                2 => [2.0, key_r, key_g, key_b],
                3 => [3.0, 0.0, 0.0, f.luma_min],
                _ => [0.0; 4],
            };

            let cb = LayerCb {
                rect: [x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5],
                color: [solid_rgb[0], solid_rgb[1], solid_rgb[2], layer.opacity.clamp(0.0, 1.0)],
                region: layer.region,
                shape: [w, h, radius, border],
                border_shadow: [border_rgb[0], border_rgb[1], border_rgb[2], 0.0],
                dims: [tex_w, tex_h, out_size.0 as f32, out_size.1 as f32],
                yuv,
                modes: [source_mode, opaque_src, u32::from(has_shape), 0],
                transform: [cos_r, sin_r, if layer.flip_h { 1.0 } else { 0.0 }, if layer.flip_v { 1.0 } else { 0.0 }],
                color_fx: [f.brightness, f.contrast, f.saturation, f.gamma],
                color_fx2: [
                    f.hue_deg.to_radians(),
                    f.sharpen.clamp(0.0, 1.0),
                    if f.has_color_fx() { 1.0 } else { 0.0 },
                    if crop_clamped { 1.0 } else { 0.0 },
                ],
                key1,
                key2: [f.key_similarity, f.key_smoothness, f.key_spill, f.luma_max],
            };

            let shadow_cb = if layer.shape.is_some_and(|s| s.shadow) {
                let blur = (18.0 * scale_min).max(2.0);
                let dy = 8.0 * scale_min;
                let mut scb = cb;
                scb.rect = [x + w * 0.5, y + h * 0.5 + dy, w * 0.5 + blur, h * 0.5 + blur];
                scb.border_shadow[3] = blur;
                scb.modes[3] = 1;
                Some(scb)
            } else {
                None
            };

            prepared.push(PreparedLayer { srv0, srv1, cb, shadow_cb });
        }

        // Update seen-CPU-ID tracking for static texture promotion and prune stale static textures.
        self.seen_cpu_ids = frame_cpu_ids;
        if seq.is_multiple_of(120) && self.static_cache.len() > 24 {
            self.static_cache
                .retain(|_, v| seq.wrapping_sub(v.last_used) < 300);
        }

        let ctx = self.studio.context();
        let _guard = self.studio.lock_context();
        // SAFETY: All pipeline states, RTV, SRVs, and constant buffer belong to `self.studio`
        // and the immediate context is serialized by `_guard`.
        unsafe {
            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: out_size.0 as f32,
                Height: out_size.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            ctx.RSSetViewports(Some(&[vp]));
            ctx.RSSetState(&self.rasterizer);
            ctx.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            ctx.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0]);
            ctx.OMSetBlendState(&self.blend_alpha, None, 0xFFFF_FFFF);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.IASetInputLayout(None);
            ctx.VSSetShader(&self.layer_vs, None);
            ctx.PSSetShader(&self.layer_ps, None);
            ctx.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            ctx.VSSetConstantBuffers(0, Some(&[Some(self.layer_cb.clone())]));
            ctx.PSSetConstantBuffers(0, Some(&[Some(self.layer_cb.clone())]));

            for item in &prepared {
                if let Some(scb) = &item.shadow_cb {
                    upload_cb(ctx, &self.layer_cb, scb)?;
                    ctx.PSSetShaderResources(0, Some(&[None, None]));
                    ctx.Draw(6, 0);
                }
                upload_cb(ctx, &self.layer_cb, &item.cb)?;
                ctx.PSSetShaderResources(0, Some(&[item.srv0.clone(), item.srv1.clone()]));
                ctx.Draw(6, 0);
            }

            ctx.PSSetShaderResources(0, Some(&[None, None]));
            ctx.OMSetRenderTargets(Some(&[None]), None);
        }
        Ok(())
    }

    fn resolve_frame_srvs(
        &mut self,
        buf: &PixelBuffer,
        seq: u64,
        next_dyn_bgra: &mut usize,
        next_dyn_nv12: &mut usize,
        frame_cpu_ids: &mut HashSet<u64>,
    ) -> Result<ResolvedTexture> {
        match buf.backing() {
            PixelBacking::GpuBgra(tex) if tex.device().same_device(&self.studio) => {
                Ok(ResolvedTexture {
                    srv0: tex.srv0().cloned(),
                    srv1: None,
                    tex_w: tex.inner().width as f32,
                    tex_h: tex.inner().height as f32,
                    mode: 1,
                    yuv: [0.0; 4],
                })
            }
            PixelBacking::GpuNv12 { tex, matrix, full_range }
                if tex.device().same_device(&self.studio) =>
            {
                Ok(ResolvedTexture {
                    srv0: tex.srv0().cloned(),
                    srv1: tex.srv1().cloned(),
                    tex_w: tex.inner().width as f32,
                    tex_h: tex.inner().height as f32,
                    mode: 2,
                    yuv: yuv_params(*matrix, *full_range),
                })
            }
            PixelBacking::Nv12Cpu { data, y_stride, uv_offset, matrix, full_range, .. } => {
                let (w, h) = (buf.width() as u32, buf.height() as u32);
                let slot_ix = *next_dyn_nv12;
                *next_dyn_nv12 += 1;
                let (y_srv, uv_srv) = self.upload_dynamic_nv12(
                    slot_ix,
                    buf.id(),
                    w,
                    h,
                    data,
                    *y_stride,
                    *uv_offset,
                )?;
                Ok(ResolvedTexture {
                    srv0: Some(y_srv),
                    srv1: Some(uv_srv),
                    tex_w: w as f32,
                    tex_h: h as f32,
                    mode: 2,
                    yuv: yuv_params(*matrix, *full_range),
                })
            }
            _ => {
                // CPU BGRA (or OpaqueLayers / cross-device fallback).
                let id = buf.id();
                frame_cpu_ids.insert(id);
                if let Some(cached) = self.static_cache.get_mut(&id) {
                    cached.last_used = seq;
                    return Ok(ResolvedTexture {
                        srv0: Some(cached.srv.clone()),
                        srv1: None,
                        tex_w: cached.width as f32,
                        tex_h: cached.height as f32,
                        mode: 1,
                        yuv: [0.0; 4],
                    });
                }
                let (w, h) = (buf.width() as u32, buf.height() as u32);
                let stride = buf.stride();
                let data = buf.bgra();
                // Promote static CPU images/text seen on consecutive frames to immutable GPU cache
                // so logos, text, and cards upload ONCE and never touch PCIe again.
                if self.seen_cpu_ids.contains(&id) && self.static_cache.len() < 64 {
                    let (tex, srv) = create_immutable_bgra(&self.studio, w, h, stride, data)?;
                    self.static_cache.insert(
                        id,
                        StaticTexture { _tex: tex, srv: srv.clone(), width: w, height: h, last_used: seq },
                    );
                    return Ok(ResolvedTexture {
                        srv0: Some(srv),
                        srv1: None,
                        tex_w: w as f32,
                        tex_h: h as f32,
                        mode: 1,
                        yuv: [0.0; 4],
                    });
                }
                let slot_ix = *next_dyn_bgra;
                *next_dyn_bgra += 1;
                let srv = self.upload_dynamic_bgra(slot_ix, id, w, h, stride, data)?;
                Ok(ResolvedTexture {
                    srv0: Some(srv),
                    srv1: None,
                    tex_w: w as f32,
                    tex_h: h as f32,
                    mode: 1,
                    yuv: [0.0; 4],
                })
            }
        }
    }

    fn upload_dynamic_bgra(
        &mut self,
        slot_ix: usize,
        buf_id: u64,
        w: u32,
        h: u32,
        stride: usize,
        data: &[u8],
    ) -> Result<ID3D11ShaderResourceView> {
        let needs_new = self
            .dynamic_bgra
            .get(slot_ix)
            .is_none_or(|s| s.width != w || s.height != h);
        if needs_new {
            let (tex, srv) = create_dynamic_tex(&self.studio, w, h, DXGI_FORMAT_B8G8R8A8_UNORM)?;
            let slot = DynamicBgraSlot { tex, srv, width: w, height: h, last_id: 0 };
            if slot_ix < self.dynamic_bgra.len() {
                self.dynamic_bgra[slot_ix] = slot;
            } else {
                self.dynamic_bgra.push(slot);
            }
        }
        let slot = &mut self.dynamic_bgra[slot_ix];
        if slot.last_id != buf_id {
            let row_bytes = (w as usize) * 4;
            let ctx = self.studio.context();
            let _guard = self.studio.lock_context();
            // SAFETY: Copies validated BGRA rows into dynamic texture mapped with WRITE_DISCARD.
            unsafe {
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                ctx.Map(&slot.tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
                let dst_pitch = mapped.RowPitch as usize;
                let dst_base = mapped.pData.cast::<u8>();
                if dst_pitch == stride && stride == row_bytes {
                    std::ptr::copy_nonoverlapping(data.as_ptr(), dst_base, row_bytes * h as usize);
                } else {
                    for y in 0..h as usize {
                        std::ptr::copy_nonoverlapping(
                            data.as_ptr().add(y * stride),
                            dst_base.add(y * dst_pitch),
                            row_bytes,
                        );
                    }
                }
                ctx.Unmap(&slot.tex, 0);
            }
            slot.last_id = buf_id;
        }
        Ok(slot.srv.clone())
    }

    fn upload_dynamic_nv12(
        &mut self,
        slot_ix: usize,
        buf_id: u64,
        w: u32,
        h: u32,
        data: &[u8],
        y_stride: usize,
        uv_offset: usize,
    ) -> Result<(ID3D11ShaderResourceView, ID3D11ShaderResourceView)> {
        let uv_w = w.div_ceil(2).max(1);
        let uv_h = h.div_ceil(2).max(1);
        let needs_new = self
            .dynamic_nv12
            .get(slot_ix)
            .is_none_or(|s| s.width != w || s.height != h);
        if needs_new {
            let (y_tex, y_srv) = create_dynamic_tex(&self.studio, w, h, DXGI_FORMAT_R8_UNORM)?;
            let (uv_tex, uv_srv) =
                create_dynamic_tex(&self.studio, uv_w, uv_h, DXGI_FORMAT_R8G8_UNORM)?;
            let slot = DynamicNv12Slot {
                y_tex,
                y_srv,
                uv_tex,
                uv_srv,
                width: w,
                height: h,
                last_id: 0,
            };
            if slot_ix < self.dynamic_nv12.len() {
                self.dynamic_nv12[slot_ix] = slot;
            } else {
                self.dynamic_nv12.push(slot);
            }
        }
        let slot = &mut self.dynamic_nv12[slot_ix];
        if slot.last_id != buf_id {
            let ctx = self.studio.context();
            let _guard = self.studio.lock_context();
            // SAFETY: Uploads validated Y and interleaved UV planes into dynamic R8/R8G8 textures.
            unsafe {
                // Y plane
                let mut ym = D3D11_MAPPED_SUBRESOURCE::default();
                ctx.Map(&slot.y_tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut ym))?;
                let y_dst_pitch = ym.RowPitch as usize;
                let y_dst = ym.pData.cast::<u8>();
                let y_row_bytes = w as usize;
                if y_dst_pitch == y_stride && y_stride == y_row_bytes {
                    std::ptr::copy_nonoverlapping(data.as_ptr(), y_dst, y_row_bytes * h as usize);
                } else {
                    for row in 0..h as usize {
                        std::ptr::copy_nonoverlapping(
                            data.as_ptr().add(row * y_stride),
                            y_dst.add(row * y_dst_pitch),
                            y_row_bytes,
                        );
                    }
                }
                ctx.Unmap(&slot.y_tex, 0);

                // UV plane
                let mut uvm = D3D11_MAPPED_SUBRESOURCE::default();
                ctx.Map(&slot.uv_tex, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut uvm))?;
                let uv_dst_pitch = uvm.RowPitch as usize;
                let uv_dst = uvm.pData.cast::<u8>();
                let uv_row_bytes = (uv_w as usize) * 2;
                let uv_src = data.as_ptr().add(uv_offset);
                if uv_dst_pitch == y_stride && y_stride == uv_row_bytes {
                    std::ptr::copy_nonoverlapping(uv_src, uv_dst, uv_row_bytes * uv_h as usize);
                } else {
                    for row in 0..uv_h as usize {
                        std::ptr::copy_nonoverlapping(
                            uv_src.add(row * y_stride),
                            uv_dst.add(row * uv_dst_pitch),
                            uv_row_bytes,
                        );
                    }
                }
                ctx.Unmap(&slot.uv_tex, 0);
            }
            slot.last_id = buf_id;
        }
        Ok((slot.y_srv.clone(), slot.uv_srv.clone()))
    }

    fn ensure_preview_stage(&mut self, w: u32, h: u32) -> Result<()> {
        if self
            .preview_stage
            .as_ref()
            .is_some_and(|s| s.width == w && s.height == h)
        {
            return Ok(());
        }
        let dev = self.studio.device();
        // SAFETY: Creates a small BGRA8 RT + matching staging texture for preview readback.
        unsafe {
            let rt_desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                ..Default::default()
            };
            let mut rt = None;
            dev.CreateTexture2D(&rt_desc, None, Some(&mut rt))
                .context("CreateTexture2D(preview RT)")?;
            let rt = rt.context("missing preview RT")?;
            let mut rtv = None;
            dev.CreateRenderTargetView(&rt, None, Some(&mut rtv))
                .context("CreateRenderTargetView(preview)")?;
            let rtv = rtv.context("missing preview RTV")?;

            let st_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..rt_desc
            };
            let mut st0 = None;
            dev.CreateTexture2D(&st_desc, None, Some(&mut st0))
                .context("CreateTexture2D(preview staging 0)")?;
            let mut st1 = None;
            dev.CreateTexture2D(&st_desc, None, Some(&mut st1))
                .context("CreateTexture2D(preview staging 1)")?;

            self.preview_stage = Some(PreviewStage {
                width: w,
                height: h,
                rt,
                rtv,
                staging: [
                    st0.context("missing preview staging 0")?,
                    st1.context("missing preview staging 1")?,
                ],
                write_ix: 0,
                primed: false,
            });
            Ok(())
        }
    }

    fn readback_preview_stage(&mut self, sync: bool) -> Result<PixelBuffer> {
        let stage = self.preview_stage.as_mut().context("missing preview stage")?;
        let (w, h) = (stage.width as usize, stage.height as usize);
        let row_bytes = w * 4;
        let mut pixels = self.preview_bytes.take(row_bytes * h);

        let ctx = self.studio.context();
        let _guard = self.studio.lock_context();
        // SAFETY: Double-buffered staging copies preview RT into `write_ix` and maps `read_ix`
        // (previous frame already completed on GPU -> zero pipeline stall in steady state).
        unsafe {
            let read_ix = if sync || !stage.primed {
                let ix = stage.write_ix;
                ctx.CopyResource(&stage.staging[ix], &stage.rt);
                stage.primed = true;
                stage.write_ix = ix ^ 1;
                ix
            } else {
                let w_ix = stage.write_ix;
                let r_ix = w_ix ^ 1;
                ctx.CopyResource(&stage.staging[w_ix], &stage.rt);
                stage.write_ix = r_ix;
                r_ix
            };
            let staging = &stage.staging[read_ix];
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .context("Map(preview staging)")?;
            let pitch = mapped.RowPitch as usize;
            let src = mapped.pData.cast::<u8>();
            if !src.is_null() && pitch >= row_bytes {
                if pitch == row_bytes {
                    std::ptr::copy_nonoverlapping(src, pixels.as_mut_ptr(), row_bytes * h);
                } else {
                    for y in 0..h {
                        std::ptr::copy_nonoverlapping(
                            src.add(y * pitch),
                            pixels.as_mut_ptr().add(y * row_bytes),
                            row_bytes,
                        );
                    }
                }
            }
            ctx.Unmap(staging, 0);
        }

        PixelBuffer::new_bgra_pooled(w, h, pixels, true, Arc::clone(&self.preview_bytes))
            .context("invalid preview dimensions")
    }
}

struct ResolvedTexture {
    srv0: Option<ID3D11ShaderResourceView>,
    srv1: Option<ID3D11ShaderResourceView>,
    tex_w: f32,
    tex_h: f32,
    mode: u32,
    yuv: [f32; 4],
}

fn rgb_to_f32(rgb: u32) -> [f32; 3] {
    [
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
    ]
}

fn yuv_params(matrix: ColorMatrix, full_range: bool) -> [f32; 4] {
    let (y_off, y_scale, c_scale) = if full_range {
        (0.0, 1.0, 1.0)
    } else {
        (16.0 / 255.0, 255.0 / 219.0, 255.0 / 224.0)
    };
    let matrix_id = match matrix {
        ColorMatrix::Bt709 => 0.0,
        ColorMatrix::Bt601 => 1.0,
        ColorMatrix::Bt2020 => 2.0,
    };
    [y_off, y_scale, c_scale, matrix_id]
}

unsafe fn compile_shader(entry: &str, target: PCSTR) -> Result<ID3DBlob> {
    let entry_c = std::ffi::CString::new(entry)?;
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: Compiles static HLSL source string with valid C entry/target strings.
    let hr = unsafe {
        D3DCompile(
            HLSL_SOURCE.as_ptr().cast(),
            HLSL_SOURCE.len(),
            s!("phoenix_compositor.hlsl"),
            None,
            None,
            PCSTR(entry_c.as_ptr().cast()),
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(e) = hr {
        let msg = errors
            .as_ref()
            .map(|b| String::from_utf8_lossy(unsafe { blob_bytes(b) }).to_string())
            .unwrap_or_default();
        return Err(anyhow!("D3DCompile({entry}) failed: {e}: {msg}"));
    }
    code.context("D3DCompile returned null blob")
}

unsafe fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: `ID3DBlob` returns a valid byte slice of length `GetBufferSize()`.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

unsafe fn create_dynamic_cb(
    dev: &windows::Win32::Graphics::Direct3D11::ID3D11Device,
    byte_width: u32,
) -> Result<ID3D11Buffer> {
    let desc = windows::Win32::Graphics::Direct3D11::D3D11_BUFFER_DESC {
        ByteWidth: (byte_width + 15) & !15,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        ..Default::default()
    };
    let mut buf = None;
    // SAFETY: Standard D3D11 constant buffer creation.
    unsafe { dev.CreateBuffer(&desc, None, Some(&mut buf)) }.context("CreateBuffer(CB)")?;
    buf.context("missing constant buffer")
}

unsafe fn upload_cb<T>(
    ctx: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    cb: &ID3D11Buffer,
    val: &T,
) -> Result<()> {
    // SAFETY: Caller holds `studio.lock_context()`; `cb` is sized for `T`.
    unsafe {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(cb, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))?;
        std::ptr::copy_nonoverlapping(val as *const T, mapped.pData.cast(), 1);
        ctx.Unmap(cb, 0);
    }
    Ok(())
}

fn create_dynamic_tex(
    studio: &D3dStudioDevice,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: 0,
    };
    // SAFETY: Creates a dynamic texture + default SRV on `studio.device()`.
    unsafe {
        let mut tex = None;
        studio
            .device()
            .CreateTexture2D(&desc, None, Some(&mut tex))
            .context("CreateTexture2D(dynamic)")?;
        let tex = tex.context("missing dynamic texture")?;
        let mut srv = None;
        studio
            .device()
            .CreateShaderResourceView(&tex, None, Some(&mut srv))
            .context("CreateShaderResourceView(dynamic)")?;
        Ok((tex, srv.context("missing dynamic SRV")?))
    }
}

fn create_immutable_bgra(
    studio: &D3dStudioDevice,
    w: u32,
    h: u32,
    stride: usize,
    data: &[u8],
) -> Result<(ID3D11Texture2D, ID3D11ShaderResourceView)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: data.as_ptr().cast(),
        SysMemPitch: stride as u32,
        SysMemSlicePitch: 0,
    };
    // SAFETY: `data` has at least `h * stride` valid bytes as guaranteed by `PixelBuffer`.
    unsafe {
        let mut tex = None;
        studio
            .device()
            .CreateTexture2D(&desc, Some(&init), Some(&mut tex))
            .context("CreateTexture2D(immutable BGRA)")?;
        let tex = tex.context("missing immutable texture")?;
        let mut srv = None;
        studio
            .device()
            .CreateShaderResourceView(&tex, None, Some(&mut srv))
            .context("CreateShaderResourceView(immutable BGRA)")?;
        Ok((tex, srv.context("missing immutable SRV")?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_compositor_renders_nv12_bgra_alpha_and_filters_accurately() -> Result<()> {
        let studio = D3dStudioDevice::shared()?;
        let mut comp = D3dCompositor::new(studio)?;

        // Base layer: CPU NV12 solid blue (0x1040C0) at 128x64
        let blue_bgra = PixelBuffer::solid(128, 64, 0x1040C0).unwrap();
        let nv12_bytes = blue_bgra.to_nv12(128, 64);
        let nv12_buf = PixelBuffer::new_nv12_cpu(
            128,
            64,
            128,
            128 * 64,
            nv12_bytes,
            ColorMatrix::Bt709,
            false,
            None,
        )
        .unwrap();

        // Overlay: 50% transparent red (0xFF0000, alpha=128) at (16, 16, 32, 32)
        let mut ov = vec![0u8; 32 * 32 * 4];
        for px in ov.chunks_exact_mut(4) {
            px.copy_from_slice(&[0, 0, 255, 128]);
        }
        let overlay = PixelBuffer::new_bgra(32, 32, ov).unwrap();

        let layers = [
            GpuLayer {
                source: GpuLayerSource::Frame(&nv12_buf),
                x: 0.0,
                y: 0.0,
                w: 128.0,
                h: 64.0,
                opacity: 1.0,
                region: [0.0, 0.0, 1.0, 1.0],
                rotation_deg: 0.0,
                flip_h: false,
                flip_v: false,
                shape: None,
                filters: GpuLayerFilters::default(),
            },
            GpuLayer {
                source: GpuLayerSource::Frame(&overlay),
                x: 16.0,
                y: 16.0,
                w: 32.0,
                h: 32.0,
                opacity: 1.0,
                region: [0.0, 0.0, 1.0, 1.0],
                rotation_deg: 0.0,
                flip_h: false,
                flip_v: false,
                shape: None,
                filters: GpuLayerFilters::default(),
            },
        ];

        let (prog, prev) = comp.render_program(&layers, (128, 64), (128, 64), Some((64, 32)))?;
        assert!(prog.is_gpu());
        let prev = prev.unwrap();
        assert_eq!((prev.width(), prev.height()), (64, 32));

        let mut direct = GpuLayer {
            source: GpuLayerSource::Frame(&prog),
            x: 0.0, y: 0.0, w: 128.0, h: 64.0, opacity: 1.0,
            region: [0.0, 0.0, 1.0, 1.0],
            rotation_deg: 0.0, flip_h: false, flip_v: false,
            shape: None, filters: GpuLayerFilters::default(),
        };
        let mut render = |l: &GpuLayer<'_>| -> Result<bool> {
            Ok(comp.render_program(std::slice::from_ref(l), (128, 64), (128, 64), None)?.0.ptr_eq(&prog))
        };
        assert!(render(&direct)?);
        direct.flip_h = true;
        assert!(!render(&direct)?);
        direct.flip_h = false;
        direct.filters.brightness = 0.1;
        assert!(!render(&direct)?);
        direct.filters.brightness = 0.0;
        direct.region[0] = 0.25;
        assert!(!render(&direct)?);

        // Verify background pixel (4, 4) is close to 0x1040C0 (BGRA = 0xC0, 0x40, 0x10, 0xFF)
        let bgra = prog.bgra();
        let bg_off = (4 * 128 + 4) * 4;
        assert!(bgra[bg_off].abs_diff(0xC0) <= 4, "B={}", bgra[bg_off]);
        assert!(bgra[bg_off + 1].abs_diff(0x40) <= 4, "G={}", bgra[bg_off + 1]);
        assert!(bgra[bg_off + 2].abs_diff(0x10) <= 4, "R={}", bgra[bg_off + 2]);
        assert_eq!(bgra[bg_off + 3], 255);

        // Verify blended overlay pixel (24, 24) has ~50% red + ~50% blue
        let ov_off = (24 * 128 + 24) * 4;
        assert!(bgra[ov_off].abs_diff(0x60) <= 6, "blended B={}", bgra[ov_off]);
        assert!(bgra[ov_off + 2].abs_diff(0x88) <= 6, "blended R={}", bgra[ov_off + 2]);
        assert_eq!(bgra[ov_off + 3], 255);

        // Verify chroma key punches out pure green (0x00B140) over blue background
        let green = PixelBuffer::solid(32, 32, 0x00B140).unwrap();
        let mut ck = GpuLayerFilters::default();
        ck.key_mode = 1;
        ck.key_rgb = 0x00B140;
        let ck_layers = [
            GpuLayer {
                source: GpuLayerSource::Color(0x1040C0),
                x: 0.0,
                y: 0.0,
                w: 64.0,
                h: 64.0,
                opacity: 1.0,
                region: [0.0, 0.0, 1.0, 1.0],
                rotation_deg: 0.0,
                flip_h: false,
                flip_v: false,
                shape: None,
                filters: GpuLayerFilters::default(),
            },
            GpuLayer {
                source: GpuLayerSource::Frame(&green),
                x: 16.0,
                y: 16.0,
                w: 32.0,
                h: 32.0,
                opacity: 1.0,
                region: [0.0, 0.0, 1.0, 1.0],
                rotation_deg: 0.0,
                flip_h: false,
                flip_v: false,
                shape: None,
                filters: ck,
            },
        ];
        let ck_out = comp.render_preview_only(&ck_layers, (64, 64), (64, 64))?;
        let mid = (32 * 64 + 32) * 4;
        assert!(ck_out.bgra()[mid].abs_diff(0xC0) <= 4, "chroma keyed pixel should show blue background");

        // Verify transition cross-fade (t = 0.5 between black and white -> ~128 gray)
        let a = [GpuLayer {
            source: GpuLayerSource::Color(0x000000),
            x: 0.0,
            y: 0.0,
            w: 64.0,
            h: 64.0,
            opacity: 1.0,
            region: [0.0, 0.0, 1.0, 1.0],
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            shape: None,
            filters: GpuLayerFilters::default(),
        }];
        let b = [GpuLayer {
            source: GpuLayerSource::Color(0xFFFFFF),
            x: 0.0,
            y: 0.0,
            w: 64.0,
            h: 64.0,
            opacity: 1.0,
            region: [0.0, 0.0, 1.0, 1.0],
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            shape: None,
            filters: GpuLayerFilters::default(),
        }];
        let (tr_out, _) = comp.render_transition(
            &a,
            Some(&b),
            0.5,
            GpuTransitionKind::Fade,
            (64, 64),
            (64, 64),
            None,
            true,
        )?;
        assert!(tr_out.bgra()[0].abs_diff(128) <= 3);
        for kind in [
            GpuTransitionKind::SwipeLeft, GpuTransitionKind::SwipeRight,
            GpuTransitionKind::SlideLeft, GpuTransitionKind::SlideRight,
            GpuTransitionKind::LumaWipe,
        ] {
            for t in [0.0, 0.5, 1.0] {
                let (out, _) = comp.render_transition(
                    &a, Some(&b), t, kind, (64, 64), (64, 64), None, true,
                )?;
                let row = out.bgra();
                if t != 0.5 {
                    let expected = if t == 0.0 { 0 } else { 255 };
                    assert!(row.chunks_exact(4).all(|px| px[0] == expected));
                } else {
                    let ends = (row[0], row[63 * 4]);
                    match kind {
                        GpuTransitionKind::SwipeLeft | GpuTransitionKind::SlideLeft => assert_eq!(ends, (0, 255)),
                        GpuTransitionKind::LumaWipe => assert_eq!(ends, (255, 255)),
                        _ => assert_eq!(ends, (255, 0)),
                    }
                }
            }
        }
        Ok(())
    }
}
