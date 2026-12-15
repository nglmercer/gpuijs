// Doing `if let` gives you nice scoping with passes/encoders
#![allow(irrefutable_let_patterns)]

use super::{BladeAtlas, BladeContext};
use crate::profile::FrameCompletion;
use crate::{
    Background, Bounds, ContentMask, Corners, DevicePixels, DrawOrder, GpuSpecs, GroupEffect,
    Hsla, MonochromeSprite, Path, Point, PolychromeSprite, PrimitiveBatch, Quad, ScaledPixels,
    Scene, Shadow, Size, TransformationMatrix, Underline,
};
#[cfg(not(target_os = "macos"))]
use crate::{VideoFrame, VideoFrameKey};
use blade_graphics as gpu;
use blade_util::{BufferBelt, BufferBeltDescriptor};
use bytemuck::{Pod, Zeroable};
#[cfg(target_os = "macos")]
use media::core_video::CVMetalTextureCache;
use std::sync::{Arc, mpsc};

const MAX_FRAME_TIME_MS: u32 = 10000;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlobalParams {
    viewport_size: [f32; 2],
    premultiplied_alpha: u32,
    pad: u32,
}

//Note: we can't use `Bounds` directly here because
// it doesn't implement Pod + Zeroable
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PodBounds {
    origin: [f32; 2],
    size: [f32; 2],
}

impl From<Bounds<ScaledPixels>> for PodBounds {
    fn from(bounds: Bounds<ScaledPixels>) -> Self {
        Self {
            origin: [bounds.origin.x.0, bounds.origin.y.0],
            size: [bounds.size.width.0, bounds.size.height.0],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SurfaceParams {
    bounds: PodBounds,
    content_mask: PodBounds,
}

// gpuijs patch: one reusable pair of NV12 plane textures.
#[cfg(not(target_os = "macos"))]
struct VideoSurfaceTexture {
    width: u32,
    height: u32,
    current_frame: Option<VideoFrameKey>,
    y_texture: gpu::Texture,
    y_view: gpu::TextureView,
    uv_texture: gpu::Texture,
    uv_view: gpu::TextureView,
}

#[cfg(not(target_os = "macos"))]
const MAX_VIDEO_SURFACE_TEXTURES: usize = 8;

#[derive(blade_macros::ShaderData)]
struct ShaderQuadsData {
    globals: GlobalParams,
    b_quads: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderShadowsData {
    globals: GlobalParams,
    b_shadows: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderPathRasterizationData {
    globals: GlobalParams,
    b_path_vertices: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderPathsData {
    globals: GlobalParams,
    t_sprite: gpu::TextureView,
    s_sprite: gpu::Sampler,
    b_path_sprites: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderUnderlinesData {
    globals: GlobalParams,
    b_underlines: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderMonoSpritesData {
    globals: GlobalParams,
    gamma_ratios: [f32; 4],
    grayscale_enhanced_contrast: f32,
    t_sprite: gpu::TextureView,
    s_sprite: gpu::Sampler,
    b_mono_sprites: gpu::BufferPiece,
}

#[derive(blade_macros::ShaderData)]
struct ShaderPolySpritesData {
    globals: GlobalParams,
    t_sprite: gpu::TextureView,
    s_sprite: gpu::Sampler,
    b_poly_sprites: gpu::BufferPiece,
}

// gpuijs patch: `GroupSpriteParams` in shaders.wgsl. A group's compositing parameters: where
// its offscreen pixels go, the CSS `filter` color matrix, and its opacity, all vec4-sized so
// the uniform layout agrees.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GroupSpriteParams {
    rotation_scale: [f32; 4],
    translation_opacity: [f32; 4],
    rows: [[f32; 4]; 4],
    offset: [f32; 4],
    // gpuijs patch: the clip active where the group was pushed, in the target's pixels:
    // origin/size, then corner radii (top left, top right, bottom right, bottom left).
    mask_origin_size: [f32; 4],
    mask_radii: [f32; 4],
    // gpuijs patch: `clip_kind`/`clip_center`/`clip_radii`/`polygon`/`mask_*` in shaders.wgsl.
    clip_kind: [f32; 4],
    clip_center: [f32; 4],
    clip_radii: [f32; 4],
    polygon: [[f32; 4]; 32],
    mask_bounds: [f32; 4],
    mask_dir: [f32; 4],
    mask_stops: [[f32; 4]; 8],
    mask_positions: [[f32; 4]; 8],
}

#[derive(blade_macros::ShaderData)]
struct ShaderGroupSpritesData {
    globals: GlobalParams,
    group_locals: GroupSpriteParams,
    t_sprite: gpu::TextureView,
    s_sprite: gpu::Sampler,
    // gpuijs patch: what a blended group composites over (see `composite_group`).
    t_dst: gpu::TextureView,
    s_dst: gpu::Sampler,
}

/// gpuijs patch: a group's `clip-path`/`mask-image`/`mix-blend-mode` as the group shader's
/// uniform arrays (kinds and blend ids as in shaders.wgsl).
#[allow(clippy::type_complexity)]
fn group_shape_params(
    effect: &GroupEffect,
) -> (
    [f32; 4],
    [f32; 4],
    [f32; 4],
    [[f32; 4]; 32],
    [f32; 4],
    [f32; 4],
    [[f32; 4]; 8],
    [[f32; 4]; 8],
) {
    use crate::scene::GroupClip;
    let mut kind = [0f32, 0.0, 0.0, effect.blend.id()];
    let mut center = [0f32; 4];
    let mut radii = [0f32; 4];
    let mut polygon = [[0f32; 4]; 32];
    match &effect.clip {
        None => {}
        Some(GroupClip::Ellipse { center: c, radii: r }) => {
            kind[0] = 1.;
            center = [c[0], c[1], r[0], r[1]];
        }
        Some(GroupClip::Polygon { points, evenodd }) => {
            kind[0] = 2.;
            kind[1] = points.len() as f32;
            kind[2] = if *evenodd { 1. } else { 0. };
            for (slot, p) in polygon.iter_mut().zip(points) {
                *slot = [p[0], p[1], 0., 0.];
            }
        }
        Some(GroupClip::Inset { bounds, radii: r }) => {
            kind[0] = 3.;
            center = [
                bounds.origin.x.0,
                bounds.origin.y.0,
                bounds.size.width.0,
                bounds.size.height.0,
            ];
            radii = [r.top_left.0, r.top_right.0, r.bottom_right.0, r.bottom_left.0];
        }
    }
    let (mask_bounds, mask_dir, mask_stops, mask_positions) =
        match &effect.mask {
            None => ([0f32; 4], [0f32; 4], [[0f32; 4]; 8], [[0f32; 4]; 8]),
            Some(mask) => {
                let radians = mask.angle.to_radians();
                let mut stops = [[0f32; 4]; 8];
                let mut positions = [[0f32; 4]; 8];
                for (i, stop) in mask.stops.iter().enumerate() {
                    stops[i] = stop.color;
                    positions[i] = [stop.at, 0., 0., 0.];
                }
                (
                    [
                        mask.bounds.origin.x.0,
                        mask.bounds.origin.y.0,
                        mask.bounds.size.width.0,
                        mask.bounds.size.height.0,
                    ],
                    [
                        radians.sin(),
                        -radians.cos(),
                        mask.stops.len() as f32,
                        if mask.luminance { 1. } else { 0. },
                    ],
                    stops,
                    positions,
                )
            }
        };
    (
        kind, center, radii, polygon, mask_bounds, mask_dir, mask_stops, mask_positions,
    )
}

// gpuijs patch: `BackdropPass` in shaders.wgsl. One pass of a backdrop blur: the rectangle of
// the target it draws, the rectangle of the source it reads, and the blur or composite
// parameters. Only vec2s and floats, so both layouts agree.
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct BackdropPass {
    dst_origin: [f32; 2],
    dst_size: [f32; 2],
    target_size: [f32; 2],
    src_origin: [f32; 2],
    src_size: [f32; 2],
    src_texture_size: [f32; 2],
    scale: [f32; 2],
    direction: [f32; 2],
    bounds_origin: [f32; 2],
    bounds_size: [f32; 2],
    radii_top: [f32; 2],
    radii_bottom: [f32; 2],
    mask_origin: [f32; 2],
    mask_size: [f32; 2],
    mask_radii_top: [f32; 2],
    mask_radii_bottom: [f32; 2],
    shadow_rg: [f32; 2],
    shadow_ba: [f32; 2],
    sigma_opacity: [f32; 2],
}

#[derive(blade_macros::ShaderData)]
struct ShaderBackdropData {
    globals: GlobalParams,
    backdrop_locals: BackdropPass,
    t_sprite: gpu::TextureView,
    s_sprite: gpu::Sampler,
}

fn check_shader_struct_size<T>(shader: &gpu::Shader, name: &str) {
    let host = std::mem::size_of::<T>();
    let shader_size = shader.get_struct_size(name) as usize;
    assert_eq!(
        host, shader_size,
        "Host struct '{name}' size doesn't match the shader"
    );
}

#[derive(blade_macros::ShaderData)]
struct ShaderSurfacesData {
    globals: GlobalParams,
    surface_locals: SurfaceParams,
    t_y: gpu::TextureView,
    t_cb_cr: gpu::TextureView,
    s_surface: gpu::Sampler,
}

#[derive(Clone, Debug, Eq, PartialEq)]
#[repr(C)]
struct PathSprite {
    bounds: Bounds<ScaledPixels>,
}

// gpuijs patch: WGSL aligns geometric vector types to 8 bytes, while these scene structs
// are scalar-aligned in Rust. Upload explicit GPU layouts instead of relying on the scene
// structs' sizes and padding.
#[derive(Clone, Debug)]
#[repr(C)]
struct BladeQuad {
    quad: Quad,
    pad: u32,
}

#[derive(Clone, Debug)]
#[repr(C)]
struct BladeShadow {
    order: DrawOrder,
    blur_radius: ScaledPixels,
    bounds: Bounds<ScaledPixels>,
    corner_radii: Corners<ScaledPixels>,
    content_mask: ContentMask<ScaledPixels>,
    color: Hsla,
    inset: u32,
    pad: u32,
    clip_bounds: Bounds<ScaledPixels>,
    clip_radii: Corners<ScaledPixels>,
}

impl From<Shadow> for BladeShadow {
    fn from(shadow: Shadow) -> Self {
        Self {
            order: shadow.order,
            blur_radius: shadow.blur_radius,
            bounds: shadow.bounds,
            corner_radii: shadow.corner_radii,
            content_mask: shadow.content_mask,
            color: shadow.color,
            inset: shadow.inset,
            pad: 0,
            clip_bounds: shadow.clip_bounds,
            clip_radii: shadow.clip_radii,
        }
    }
}

#[derive(Clone, Debug)]
#[repr(C)]
struct BladePathRasterizationVertex {
    xy_position: Point<ScaledPixels>,
    st_position: Point<f32>,
    color: Background,
    pad: u32,
    bounds: Bounds<ScaledPixels>,
}

#[derive(Clone, Debug)]
#[repr(C)]
struct BladePolychromeSprite {
    order: DrawOrder,
    pad: u32,
    grayscale: u32,
    opacity: f32,
    bounds: Bounds<ScaledPixels>,
    content_mask: ContentMask<ScaledPixels>,
    corner_radii: Corners<ScaledPixels>,
    tile: crate::AtlasTile,
}

impl From<PolychromeSprite> for BladePolychromeSprite {
    fn from(sprite: PolychromeSprite) -> Self {
        Self {
            order: sprite.order,
            pad: sprite.pad,
            grayscale: sprite.grayscale as u32,
            opacity: sprite.opacity,
            bounds: sprite.bounds,
            content_mask: sprite.content_mask,
            corner_radii: sprite.corner_radii,
            tile: sprite.tile,
        }
    }
}

struct BladePipelines {
    quads: gpu::RenderPipeline,
    shadows: gpu::RenderPipeline,
    path_rasterization: gpu::RenderPipeline,
    paths: gpu::RenderPipeline,
    underlines: gpu::RenderPipeline,
    mono_sprites: gpu::RenderPipeline,
    poly_sprites: gpu::RenderPipeline,
    surfaces: gpu::RenderPipeline,
    groups: gpu::RenderPipeline,
    /// gpuijs patch: a blended group's composite replaces its texels (the shader blends
    /// with the copied target itself).
    groups_blend: gpu::RenderPipeline,
    /// gpuijs patch: replacement-blended transparent writes used to recycle a group's texture.
    group_clear: gpu::RenderPipeline,
    backdrop_downsample: gpu::RenderPipeline,
    backdrop_blur: gpu::RenderPipeline,
    backdrop_composite: gpu::RenderPipeline,
}

impl BladePipelines {
    fn new(gpu: &gpu::Context, surface_info: gpu::SurfaceInfo, path_sample_count: u32) -> Self {
        use gpu::ShaderData as _;

        log::info!(
            "Initializing Blade pipelines for surface {:?}",
            surface_info
        );
        let shader = gpu.create_shader(gpu::ShaderDesc {
            source: include_str!("shaders.wgsl"),
        });

        check_shader_struct_size::<GlobalParams>(&shader, "GlobalParams");
        check_shader_struct_size::<SurfaceParams>(&shader, "SurfaceParams");
        check_shader_struct_size::<BladeQuad>(&shader, "Quad");
        check_shader_struct_size::<BladeShadow>(&shader, "Shadow");
        check_shader_struct_size::<BladePathRasterizationVertex>(
            &shader,
            "PathRasterizationVertex",
        );
        check_shader_struct_size::<PathSprite>(&shader, "PathSprite");
        check_shader_struct_size::<Underline>(&shader, "Underline");
        check_shader_struct_size::<MonochromeSprite>(&shader, "MonochromeSprite");
        check_shader_struct_size::<BladePolychromeSprite>(&shader, "PolychromeSprite");
        check_shader_struct_size::<GroupSpriteParams>(&shader, "GroupSpriteParams");
        check_shader_struct_size::<BackdropPass>(&shader, "BackdropPass");

        // See https://apoorvaj.io/alpha-compositing-opengl-blending-and-premultiplied-alpha/
        let blend_mode = match surface_info.alpha {
            gpu::AlphaMode::Ignored => gpu::BlendState::ALPHA_BLENDING,
            gpu::AlphaMode::PreMultiplied => gpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            gpu::AlphaMode::PostMultiplied => gpu::BlendState::ALPHA_BLENDING,
        };
        let color_targets = &[gpu::ColorTargetState {
            format: surface_info.format,
            blend: Some(blend_mode),
            write_mask: gpu::ColorWrites::default(),
        }];

        Self {
            quads: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "quads",
                data_layouts: &[&ShaderQuadsData::layout()],
                vertex: shader.at("vs_quad"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_quad")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            }),
            shadows: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "shadows",
                data_layouts: &[&ShaderShadowsData::layout()],
                vertex: shader.at("vs_shadow"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_shadow")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            }),
            path_rasterization: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "path_rasterization",
                data_layouts: &[&ShaderPathRasterizationData::layout()],
                vertex: shader.at("vs_path_rasterization"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_path_rasterization")),
                // The original implementation was using ADDITIVE blende mode,
                // I don't know why
                // color_targets: &[gpu::ColorTargetState {
                //     format: PATH_TEXTURE_FORMAT,
                //     blend: Some(gpu::BlendState::ADDITIVE),
                //     write_mask: gpu::ColorWrites::default(),
                // }],
                color_targets: &[gpu::ColorTargetState {
                    format: surface_info.format,
                    blend: Some(gpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                    write_mask: gpu::ColorWrites::default(),
                }],
                multisample_state: gpu::MultisampleState {
                    sample_count: path_sample_count,
                    ..Default::default()
                },
            }),
            paths: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "paths",
                data_layouts: &[&ShaderPathsData::layout()],
                vertex: shader.at("vs_path"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_path")),
                color_targets: &[gpu::ColorTargetState {
                    format: surface_info.format,
                    blend: Some(gpu::BlendState {
                        color: gpu::BlendComponent::OVER,
                        alpha: gpu::BlendComponent::ADDITIVE,
                    }),
                    write_mask: gpu::ColorWrites::default(),
                }],
                multisample_state: gpu::MultisampleState::default(),
            }),
            underlines: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "underlines",
                data_layouts: &[&ShaderUnderlinesData::layout()],
                vertex: shader.at("vs_underline"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_underline")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            }),
            mono_sprites: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "mono-sprites",
                data_layouts: &[&ShaderMonoSpritesData::layout()],
                vertex: shader.at("vs_mono_sprite"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_mono_sprite")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            }),
            poly_sprites: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "poly-sprites",
                data_layouts: &[&ShaderPolySpritesData::layout()],
                vertex: shader.at("vs_poly_sprite"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_poly_sprite")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            }),
            surfaces: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "surfaces",
                data_layouts: &[&ShaderSurfacesData::layout()],
                vertex: shader.at("vs_surface"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_surface")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            }),
            groups: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "groups",
                data_layouts: &[&ShaderGroupSpritesData::layout()],
                vertex: shader.at("vs_group_sprite"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_group_sprite")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            }),
            // gpuijs patch: a blended group's composite replaces its texels with the
            // shader's blend against the copied target.
            groups_blend: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "groups blend",
                data_layouts: &[&ShaderGroupSpritesData::layout()],
                vertex: shader.at("vs_group_sprite"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_group_sprite")),
                color_targets: &[gpu::ColorTargetState {
                    format: surface_info.format,
                    blend: Some(gpu::BlendState::REPLACE),
                    write_mask: gpu::ColorWrites::default(),
                }],
                multisample_state: gpu::MultisampleState::default(),
            }),
            group_clear: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "group clear",
                data_layouts: &[&ShaderGroupSpritesData::layout()],
                vertex: shader.at("vs_group_sprite"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_group_clear")),
                color_targets: &[gpu::ColorTargetState {
                    format: surface_info.format,
                    blend: Some(gpu::BlendState::REPLACE),
                    write_mask: gpu::ColorWrites::default(),
                }],
                multisample_state: gpu::MultisampleState::default(),
            }),
            // gpuijs patch: the scratch passes overwrite every texel they read, so no blending;
            // the composite blends the blurred texels in, their alpha premultiplied in-shader.
            backdrop_downsample: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "backdrop downsample",
                data_layouts: &[&ShaderBackdropData::layout()],
                vertex: shader.at("vs_backdrop"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_backdrop_downsample")),
                color_targets: &[gpu::ColorTargetState {
                    format: surface_info.format,
                    blend: Some(gpu::BlendState::REPLACE),
                    write_mask: gpu::ColorWrites::default(),
                }],
                multisample_state: gpu::MultisampleState::default(),
            }),
            backdrop_blur: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "backdrop blur",
                data_layouts: &[&ShaderBackdropData::layout()],
                vertex: shader.at("vs_backdrop"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_backdrop_blur")),
                color_targets: &[gpu::ColorTargetState {
                    format: surface_info.format,
                    blend: Some(gpu::BlendState::REPLACE),
                    write_mask: gpu::ColorWrites::default(),
                }],
                multisample_state: gpu::MultisampleState::default(),
            }),
            backdrop_composite: gpu.create_render_pipeline(gpu::RenderPipelineDesc {
                name: "backdrop composite",
                data_layouts: &[&ShaderBackdropData::layout()],
                vertex: shader.at("vs_backdrop"),
                vertex_fetches: &[],
                primitive: gpu::PrimitiveState {
                    topology: gpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                fragment: Some(shader.at("fs_backdrop_composite")),
                color_targets,
                multisample_state: gpu::MultisampleState::default(),
            }),
        }
    }

    fn destroy(&mut self, gpu: &gpu::Context) {
        gpu.destroy_render_pipeline(&mut self.quads);
        gpu.destroy_render_pipeline(&mut self.shadows);
        gpu.destroy_render_pipeline(&mut self.path_rasterization);
        gpu.destroy_render_pipeline(&mut self.paths);
        gpu.destroy_render_pipeline(&mut self.underlines);
        gpu.destroy_render_pipeline(&mut self.mono_sprites);
        gpu.destroy_render_pipeline(&mut self.poly_sprites);
        gpu.destroy_render_pipeline(&mut self.surfaces);
        gpu.destroy_render_pipeline(&mut self.groups);
        gpu.destroy_render_pipeline(&mut self.groups_blend);
        gpu.destroy_render_pipeline(&mut self.group_clear);
        gpu.destroy_render_pipeline(&mut self.backdrop_downsample);
        gpu.destroy_render_pipeline(&mut self.backdrop_blur);
        gpu.destroy_render_pipeline(&mut self.backdrop_composite);
    }
}

pub struct BladeSurfaceConfig {
    pub size: gpu::Extent,
    pub transparent: bool,
}

//Note: we could see some of these fields moved into `BladeContext`
// so that they are shared between windows. E.g. `pipelines`.
// But that is complicated by the fact that pipelines depend on
// the format and alpha mode.

/// gpuijs patch: whether damage-tracked rendering is active for this device. Defaults on
/// for software rasterizers, where full-window rasterization dominates frame cost;
/// `GPUIJS_DAMAGE=0` disables and `GPUIJS_DAMAGE=1` forces it on anywhere.
fn damage_enabled_for(gpu: &gpu::Context) -> bool {
    match std::env::var("GPUIJS_DAMAGE").ok().as_deref() {
        Some("0") | Some("off") => false,
        Some("1") | Some("on") => true,
        _ => gpu.device_information().is_software_emulated,
    }
}

pub struct BladeRenderer {
    gpu: Arc<gpu::Context>,
    surface: gpu::Surface,
    surface_config: gpu::SurfaceConfig,
    command_encoder: gpu::CommandEncoder,
    last_sync_point: Option<gpu::SyncPoint>,
    completion_queue: Option<mpsc::SyncSender<(gpu::SyncPoint, FrameCompletion)>>,
    pipelines: BladePipelines,
    instance_belt: BufferBelt,
    atlas: Arc<BladeAtlas>,
    atlas_sampler: gpu::Sampler,
    #[cfg(target_os = "macos")]
    core_video_texture_cache: CVMetalTextureCache,
    path_intermediate_texture: gpu::Texture,
    path_intermediate_texture_view: gpu::TextureView,
    path_intermediate_msaa_texture: Option<gpu::Texture>,
    path_intermediate_msaa_texture_view: Option<gpu::TextureView>,
    rendering_parameters: RenderingParameters,
    /// gpuijs patch: where groups draw before they are composited, one per nesting level.
    group_textures: Vec<(gpu::Texture, gpu::TextureView)>,
    /// gpuijs patch: the half-size pair a backdrop blur ping-pongs through.
    backdrop_textures: [(gpu::Texture, gpu::TextureView); 2],
    /// gpuijs patch: a viewport-sized copy of a blend composite's target, made just
    /// before compositing so the shader can read what is below the group.
    blend_texture: (gpu::Texture, gpu::TextureView),
    /// gpuijs patch: CPU-decoded NV12 frames uploaded for the surface shader. Entries are
    /// reused by size; `current_frame` skips the upload when the same frame paints again.
    #[cfg(not(target_os = "macos"))]
    video_surfaces: Vec<VideoSurfaceTexture>,
    /// gpuijs patch: software rasterizers pay for every blurred pixel synchronously. When one
    /// is in use, blur passes are omitted and shadows keep only their unblurred silhouettes.
    degrade_software_effects: bool,
    /// gpuijs patch: persistent framebuffer the scene renders into when damage tracking is
    /// active. Unlike swapchain images it never rotates, so untouched pixels keep their
    /// contents across frames and only the damaged region needs re-rasterization; the frame
    /// is then copied whole into the acquired swapchain image.
    scene_texture: gpu::Texture,
    scene_texture_view: gpu::TextureView,
    /// gpuijs patch: frame-to-frame damaged-region computation, see `scene_damage`.
    damage_tracker: crate::scene_damage::DamageTracker,
    /// gpuijs patch: whether damage-tracked rendering is active. Defaults on for software
    /// rasterizers, where full-window rasterization dominates frame cost; `GPUIJS_DAMAGE=0`
    /// disables and `GPUIJS_DAMAGE=1` forces it on anywhere.
    damage_enabled: bool,
    /// gpuijs patch: the scene texture is transitioned once, lazily: `init_texture`
    /// discards contents (it barriers from the undefined layout), so running it every frame
    /// would destroy exactly the persistence damage tracking depends on.
    scene_texture_initialized: bool,
}

/// gpuijs patch: how deep groups may nest and still composite; deeper groups draw uncomposited.
const MAX_GROUP_DEPTH: usize = 3;

fn group_output_scissor(effect: &GroupEffect, viewport: gpu::Extent) -> Option<gpu::ScissorRect> {
    let mut local = effect.content_bounds?;
    let mut expand = 0.0f32;
    if let Some((filter, _)) = &effect.filter {
        expand = expand.max(filter.blur.0 * 3.0);
        if let Some(shadow) = filter.drop_shadow {
            expand = expand.max(
                shadow.blur.0 * 3.0 + shadow.offset[0].abs().max(shadow.offset[1].abs()),
            );
        }
    }
    if expand > 0.0 {
        local = local.dilate(ScaledPixels(expand));
    }

    let x0 = local.origin.x.0;
    let y0 = local.origin.y.0;
    let x1 = x0 + local.size.width.0;
    let y1 = y0 + local.size.height.0;
    let rs = effect.transform.rotation_scale;
    let [tx, ty] = effect.transform.translation;
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let px = rs[0][0] * x + rs[0][1] * y + tx;
        let py = rs[1][0] * x + rs[1][1] * y + ty;
        min_x = min_x.min(px);
        min_y = min_y.min(py);
        max_x = max_x.max(px);
        max_y = max_y.max(py);
    }

    let width = viewport.width as f32;
    let height = viewport.height as f32;
    let left = min_x.floor().max(0.0);
    let top = min_y.floor().max(0.0);
    let right = max_x.ceil().min(width);
    let bottom = max_y.ceil().min(height);
    let mask = effect.content_mask.bounds;
    let left = left.max(mask.origin.x.0.floor()).max(0.0);
    let top = top.max(mask.origin.y.0.floor()).max(0.0);
    let right = right.min((mask.origin.x.0 + mask.size.width.0).ceil()).min(width);
    let bottom = bottom.min((mask.origin.y.0 + mask.size.height.0).ceil()).min(height);
    if right <= left || bottom <= top {
        return None;
    }
    Some(gpu::ScissorRect {
        x: left as i32,
        y: top as i32,
        w: (right - left).ceil().max(1.0) as u32,
        h: (bottom - top).ceil().max(1.0) as u32,
    })
}

fn group_source_scissor(effect: &GroupEffect, viewport: gpu::Extent) -> Option<gpu::ScissorRect> {
    let mut local = effect.content_bounds?;
    if let Some((_, area)) = &effect.filter {
        // Filter and drop-shadow scratch passes read transparent padding inside the
        // element's filter area too, not only pixels a primitive painted.
        local = local.union(area);
    }
    let width = viewport.width as f32;
    let height = viewport.height as f32;
    let rs = effect.transform.rotation_scale;
    if (rs[0][0] - 1.0).abs() > f32::EPSILON
        || rs[0][1].abs() > f32::EPSILON
        || rs[1][0].abs() > f32::EPSILON
        || (rs[1][1] - 1.0).abs() > f32::EPSILON
    {
        // The output scissor is an axis-aligned box around transformed content. For scaled
        // or rotated groups its inverse-mapped source footprint is larger than the painted
        // bounds; use the whole texture rather than leaving stale pixels sampleable.
        return Some(gpu::ScissorRect {
            x: 0,
            y: 0,
            w: viewport.width,
            h: viewport.height,
        });
    }
    let left = local.origin.x.0.floor().max(0.0);
    let top = local.origin.y.0.floor().max(0.0);
    let right = (local.origin.x.0 + local.size.width.0).ceil().min(width);
    let bottom = (local.origin.y.0 + local.size.height.0).ceil().min(height);
    if right <= left || bottom <= top {
        return None;
    }
    Some(gpu::ScissorRect {
        x: left as i32,
        y: top as i32,
        w: (right - left).ceil().max(1.0) as u32,
        h: (bottom - top).ceil().max(1.0) as u32,
    })
}

impl BladeRenderer {
    pub fn new<I: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle>(
        context: &BladeContext,
        window: &I,
        config: BladeSurfaceConfig,
    ) -> anyhow::Result<Self> {
        let mut surface_usage = gpu::TextureUsage::TARGET | gpu::TextureUsage::RESOURCE;
        if damage_enabled_for(&context.gpu) {
            // The frame copy out of the persistent scene texture needs it.
            surface_usage |= gpu::TextureUsage::COPY;
        }
        let surface_config = gpu::SurfaceConfig {
            size: config.size,
            usage: surface_usage,
            display_sync: gpu::DisplaySync::Recent,
            color_space: gpu::ColorSpace::Srgb,
            allow_exclusive_full_screen: false,
            transparent: config.transparent,
        };
        let surface = context
            .gpu
            .create_surface_configured(window, surface_config)
            .map_err(|err| anyhow::anyhow!("Failed to create surface: {err:?}"))?;

        let command_encoder = context.gpu.create_command_encoder(gpu::CommandEncoderDesc {
            name: "main",
            buffer_count: 2,
        });
        let rendering_parameters = RenderingParameters::from_env(context);
        let pipelines = BladePipelines::new(
            &context.gpu,
            surface.info(),
            rendering_parameters.path_sample_count,
        );
        let instance_belt = BufferBelt::new(BufferBeltDescriptor {
            memory: gpu::Memory::Shared,
            min_chunk_size: 0x1000,
            alignment: 0x40, // Vulkan `minStorageBufferOffsetAlignment` on Intel Xe
        });
        let atlas = Arc::new(BladeAtlas::new(&context.gpu));
        let atlas_sampler = context.gpu.create_sampler(gpu::SamplerDesc {
            name: "path rasterization sampler",
            mag_filter: gpu::FilterMode::Linear,
            min_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });

        let (path_intermediate_texture, path_intermediate_texture_view) =
            create_path_intermediate_texture(
                &context.gpu,
                surface.info().format,
                config.size.width,
                config.size.height,
            );
        let (path_intermediate_msaa_texture, path_intermediate_msaa_texture_view) =
            create_msaa_texture_if_needed(
                &context.gpu,
                surface.info().format,
                config.size.width,
                config.size.height,
                rendering_parameters.path_sample_count,
            )
            .unzip();

        #[cfg(target_os = "macos")]
        let core_video_texture_cache = unsafe {
            CVMetalTextureCache::new(
                objc2::rc::Retained::as_ptr(&context.gpu.metal_device()) as *mut _
            )
            .unwrap()
        };

        let group_textures = (0..MAX_GROUP_DEPTH)
            .map(|_| {
                create_group_texture(
                    &context.gpu,
                    surface.info().format,
                    config.size.width.max(1),
                    config.size.height.max(1),
                )
            })
            .collect();

        let backdrop_textures: [(gpu::Texture, gpu::TextureView); 2] = [0, 1].map(|_| {
            create_group_texture(
                &context.gpu,
                surface.info().format,
                config.size.width.div_ceil(2).max(1),
                config.size.height.div_ceil(2).max(1),
            )
        });

        let blend_texture = create_group_texture(
            &context.gpu,
            surface.info().format,
            config.size.width.max(1),
            config.size.height.max(1),
        );

        // gpuijs patch: the scene texture is a full extra framebuffer; with damage tracking
        // disabled it is never used, so a 1x1 placeholder keeps the memory cost negligible.
        let scene_texture_size = if damage_enabled_for(&context.gpu) {
            (config.size.width.max(1), config.size.height.max(1))
        } else {
            (1, 1)
        };
        let (scene_texture, scene_texture_view) = create_group_texture(
            &context.gpu,
            surface.info().format,
            scene_texture_size.0,
            scene_texture_size.1,
        );


        Ok(Self {
            gpu: Arc::clone(&context.gpu),
            surface,
            surface_config,
            command_encoder,
            last_sync_point: None,
            completion_queue: None,
            pipelines,
            instance_belt,
            atlas,
            atlas_sampler,
            #[cfg(target_os = "macos")]
            core_video_texture_cache,
            path_intermediate_texture,
            path_intermediate_texture_view,
            path_intermediate_msaa_texture,
            path_intermediate_msaa_texture_view,
            rendering_parameters,
            group_textures,
            backdrop_textures,
            blend_texture,
            #[cfg(not(target_os = "macos"))]
            video_surfaces: Vec::new(),
            degrade_software_effects: context.gpu.device_information().is_software_emulated
                && std::env::var("GPUIJS_SOFTWARE_EFFECTS").map_or(true, |mode| mode != "full"),
            scene_texture,
            scene_texture_view,
            damage_tracker: crate::scene_damage::DamageTracker::default(),
            damage_enabled: damage_enabled_for(&context.gpu),
            scene_texture_initialized: false,
        })
    }

    fn wait_for_gpu(&mut self) {
        if let Some(last_sp) = self.last_sync_point.take()
            && !self.gpu.wait_for(&last_sp, MAX_FRAME_TIME_MS)
        {
            log::error!("GPU hung");
            #[cfg(target_os = "linux")]
            if self.gpu.device_information().driver_name == "radv" {
                log::error!(
                    "there's a known bug with amdgpu/radv, try setting ZED_PATH_SAMPLE_COUNT=0 as a workaround"
                );
                log::error!(
                    "if that helps you're running into https://github.com/zed-industries/zed/issues/26143"
                );
            }
            log::error!(
                "your device information is: {:?}",
                self.gpu.device_information()
            );
            while !self.gpu.wait_for(&last_sp, MAX_FRAME_TIME_MS) {}
        }
    }

    pub fn update_drawable_size(&mut self, size: Size<DevicePixels>) {
        self.update_drawable_size_impl(size, false);
    }

    /// Like `update_drawable_size` but skips the check that the size has changed. This is useful in
    /// cases like restoring a window from minimization where the size is the same but the
    /// renderer's swap chain needs to be recreated.
    #[cfg_attr(
        any(target_os = "macos", target_os = "linux", target_os = "freebsd"),
        allow(dead_code)
    )]
    pub fn update_drawable_size_even_if_unchanged(&mut self, size: Size<DevicePixels>) {
        self.update_drawable_size_impl(size, true);
    }

    /// Replace the platform surface while preserving renderer-owned state such as the
    /// sprite atlas. This is used when a platform requires a fresh native surface for
    /// a window that logically keeps its existing contents.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn replace_surface<
        I: raw_window_handle::HasWindowHandle + raw_window_handle::HasDisplayHandle,
    >(
        &mut self,
        window: &I,
        config: BladeSurfaceConfig,
    ) -> anyhow::Result<()> {
        self.wait_for_gpu();
        let mut surface_usage = gpu::TextureUsage::TARGET | gpu::TextureUsage::RESOURCE;
        if damage_enabled_for(&self.gpu) {
            // The frame copy out of the persistent scene texture needs it.
            surface_usage |= gpu::TextureUsage::COPY;
        }
        let surface_config = gpu::SurfaceConfig {
            size: config.size,
            usage: surface_usage,
            display_sync: gpu::DisplaySync::Recent,
            color_space: gpu::ColorSpace::Srgb,
            allow_exclusive_full_screen: false,
            transparent: config.transparent,
        };
        let surface = self
            .gpu
            .create_surface_configured(window, surface_config)
            .map_err(|err| anyhow::anyhow!("Failed to create surface: {err:?}"))?;
        let pipelines_changed = surface.info().format != self.surface.info().format
            || surface.info().alpha != self.surface.info().alpha;

        self.gpu.destroy_surface(&mut self.surface);
        self.surface = surface;
        self.surface_config = surface_config;
        // gpuijs patch: the new surface has none of the old pixels; without this an unchanged
        // scene would skip its first frame and the window would stay blank.
        self.damage_tracker.invalidate();
        if pipelines_changed {
            self.pipelines.destroy(&self.gpu);
            self.pipelines = BladePipelines::new(
                &self.gpu,
                self.surface.info(),
                self.rendering_parameters.path_sample_count,
            );
        }
        self.resize_render_targets(surface_config.size);
        Ok(())
    }

    fn update_drawable_size_impl(&mut self, size: Size<DevicePixels>, always_resize: bool) {
        let gpu_size = gpu::Extent {
            width: size.width.0 as u32,
            height: size.height.0 as u32,
            depth: 1,
        };

        if always_resize || gpu_size != self.surface_config.size {
            self.wait_for_gpu();
            self.surface_config.size = gpu_size;
            self.gpu
                .reconfigure_surface(&mut self.surface, self.surface_config);
            self.resize_render_targets(gpu_size);
        }
    }

    fn resize_render_targets(&mut self, gpu_size: gpu::Extent) {
        self.gpu.destroy_texture(self.path_intermediate_texture);
        self.gpu
            .destroy_texture_view(self.path_intermediate_texture_view);
        if let Some(msaa_texture) = self.path_intermediate_msaa_texture {
            self.gpu.destroy_texture(msaa_texture);
        }
        if let Some(msaa_view) = self.path_intermediate_msaa_texture_view {
            self.gpu.destroy_texture_view(msaa_view);
        }
        let (path_intermediate_texture, path_intermediate_texture_view) =
            create_path_intermediate_texture(
                &self.gpu,
                self.surface.info().format,
                gpu_size.width,
                gpu_size.height,
            );
        self.path_intermediate_texture = path_intermediate_texture;
        self.path_intermediate_texture_view = path_intermediate_texture_view;
        let (path_intermediate_msaa_texture, path_intermediate_msaa_texture_view) =
            create_msaa_texture_if_needed(
                &self.gpu,
                self.surface.info().format,
                gpu_size.width,
                gpu_size.height,
                self.rendering_parameters.path_sample_count,
            )
            .unzip();
        self.path_intermediate_msaa_texture = path_intermediate_msaa_texture;
        self.path_intermediate_msaa_texture_view = path_intermediate_msaa_texture_view;
        for (texture, view) in std::mem::take(&mut self.group_textures) {
            self.gpu.destroy_texture_view(view);
            self.gpu.destroy_texture(texture);
        }
        self.group_textures = (0..MAX_GROUP_DEPTH)
            .map(|_| {
                create_group_texture(
                    &self.gpu,
                    self.surface.info().format,
                    gpu_size.width.max(1),
                    gpu_size.height.max(1),
                )
            })
            .collect();
        for (texture, view) in std::mem::take(&mut self.backdrop_textures) {
            self.gpu.destroy_texture_view(view);
            self.gpu.destroy_texture(texture);
        }
        self.backdrop_textures = [0, 1].map(|_| {
            create_group_texture(
                &self.gpu,
                self.surface.info().format,
                gpu_size.width.div_ceil(2).max(1),
                gpu_size.height.div_ceil(2).max(1),
            )
        });
        let (texture, view) = std::mem::replace(
            &mut self.blend_texture,
            create_group_texture(
                &self.gpu,
                self.surface.info().format,
                gpu_size.width.max(1),
                gpu_size.height.max(1),
            ),
        );
        self.gpu.destroy_texture_view(view);
        self.gpu.destroy_texture(texture);
        let old_view = self.scene_texture_view;
        let old_texture = self.scene_texture;
        let scene_texture_size = if damage_enabled_for(&self.gpu) {
            (gpu_size.width.max(1), gpu_size.height.max(1))
        } else {
            (1, 1)
        };
        let (texture, view) = create_group_texture(
            &self.gpu,
            self.surface.info().format,
            scene_texture_size.0,
            scene_texture_size.1,
        );
        self.scene_texture = texture;
        self.scene_texture_view = view;
        self.gpu.destroy_texture_view(old_view);
        self.gpu.destroy_texture(old_texture);
        self.scene_texture_initialized = false;
    }

    pub fn update_transparency(&mut self, transparent: bool) {
        if transparent != self.surface_config.transparent {
            self.wait_for_gpu();
            self.surface_config.transparent = transparent;
            self.gpu
                .reconfigure_surface(&mut self.surface, self.surface_config);
            self.pipelines.destroy(&self.gpu);
            self.pipelines = BladePipelines::new(
                &self.gpu,
                self.surface.info(),
                self.rendering_parameters.path_sample_count,
            );
        }
    }

    #[cfg_attr(
        any(target_os = "macos", feature = "wayland", target_os = "windows"),
        allow(dead_code)
    )]
    pub fn viewport_size(&self) -> gpu::Extent {
        self.surface_config.size
    }

    pub fn sprite_atlas(&self) -> &Arc<BladeAtlas> {
        &self.atlas
    }

    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn gpu_specs(&self) -> GpuSpecs {
        let info = self.gpu.device_information();

        GpuSpecs {
            is_software_emulated: info.is_software_emulated,
            device_name: info.device_name.clone(),
            driver_name: info.driver_name.clone(),
            driver_info: info.driver_info.clone(),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn layer(&self) -> metal::MetalLayer {
        unsafe { foreign_types::ForeignType::from_ptr(self.layer_ptr()) }
    }

    #[cfg(target_os = "macos")]
    pub fn layer_ptr(&self) -> *mut metal::CAMetalLayer {
        objc2::rc::Retained::as_ptr(&self.surface.metal_layer()) as *mut _
    }

    #[profiling::function]
    fn draw_paths_to_intermediate(
        &mut self,
        paths: &[Path<ScaledPixels>],
        width: f32,
        height: f32,
    ) {
        self.command_encoder
            .init_texture(self.path_intermediate_texture);
        if let Some(msaa_texture) = self.path_intermediate_msaa_texture {
            self.command_encoder.init_texture(msaa_texture);
        }

        let target = if let Some(msaa_view) = self.path_intermediate_msaa_texture_view {
            gpu::RenderTarget {
                view: msaa_view,
                init_op: gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack),
                finish_op: gpu::FinishOp::ResolveTo(self.path_intermediate_texture_view),
            }
        } else {
            gpu::RenderTarget {
                view: self.path_intermediate_texture_view,
                init_op: gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack),
                finish_op: gpu::FinishOp::Store,
            }
        };
        if let mut pass = self.command_encoder.render(
            "rasterize paths",
            gpu::RenderTargetSet {
                colors: &[target],
                depth_stencil: None,
            },
        ) {
            let globals = GlobalParams {
                viewport_size: [width, height],
                premultiplied_alpha: 0,
                pad: 0,
            };
            let mut encoder = pass.with(&self.pipelines.path_rasterization);

            let mut vertices = Vec::new();
            for path in paths {
                vertices.extend(path.vertices.iter().map(|v| BladePathRasterizationVertex {
                    xy_position: v.xy_position,
                    st_position: v.st_position,
                    color: path.color,
                    pad: 0,
                    bounds: path.clipped_bounds(),
                }));
            }
            let vertex_buf = unsafe { self.instance_belt.alloc_typed(&vertices, &self.gpu) };
            encoder.bind(
                0,
                &ShaderPathRasterizationData {
                    globals,
                    b_path_vertices: vertex_buf,
                },
            );
            encoder.draw(0, vertices.len() as u32, 0, 1);
        }
    }

    pub fn destroy(&mut self) {
        self.wait_for_gpu();
        self.completion_queue.take();
        self.atlas.destroy();
        self.gpu.destroy_sampler(self.atlas_sampler);
        self.instance_belt.destroy(&self.gpu);
        #[cfg(not(target_os = "macos"))]
        for entry in std::mem::take(&mut self.video_surfaces) {
            self.destroy_video_surface_texture(entry);
        }
        self.gpu.destroy_command_encoder(&mut self.command_encoder);
        self.pipelines.destroy(&self.gpu);
        self.gpu.destroy_surface(&mut self.surface);
        self.gpu.destroy_texture(self.path_intermediate_texture);
        self.gpu
            .destroy_texture_view(self.path_intermediate_texture_view);
        for (texture, view) in std::mem::take(&mut self.group_textures) {
            self.gpu.destroy_texture_view(view);
            self.gpu.destroy_texture(texture);
        }
        for (texture, view) in std::mem::take(&mut self.backdrop_textures) {
            self.gpu.destroy_texture_view(view);
            self.gpu.destroy_texture(texture);
        }
        self.gpu.destroy_texture_view(self.blend_texture.1);
        self.gpu.destroy_texture(self.blend_texture.0);
        self.gpu.destroy_texture_view(self.scene_texture_view);
        self.gpu.destroy_texture(self.scene_texture);
        if let Some(msaa_texture) = self.path_intermediate_msaa_texture {
            self.gpu.destroy_texture(msaa_texture);
        }
        if let Some(msaa_view) = self.path_intermediate_msaa_texture_view {
            self.gpu.destroy_texture_view(msaa_view);
        }
    }

    /// gpuijs patch: the shared part of a blur: `src` of `source` halved into the scratch
    /// textures until a few texels of blur remain, then blurred there in two 1-D passes.
    /// Returns the scratch texture view holding the blurred texels, their rectangle in it, and
    /// the downscaling factor.
    fn blur_to_scratch(
        &mut self,
        source: gpu::TextureView,
        src: [f32; 4],
        src_texture_size: [f32; 2],
        sigma: f32,
        globals: GlobalParams,
    ) -> (gpu::TextureView, [f32; 4], f32) {
        let levels = backdrop_levels(sigma);
        let scratch_size = [
            self.surface_config.size.width.div_ceil(2).max(1) as f32,
            self.surface_config.size.height.div_ceil(2).max(1) as f32,
        ];
        let pass = |dst: [f32; 4], target_size, src: [f32; 4], src_texture_size, scale| {
            BackdropPass {
                dst_origin: [dst[0], dst[1]],
                dst_size: [dst[2], dst[3]],
                target_size,
                src_origin: [src[0], src[1]],
                src_size: [src[2], src[3]],
                src_texture_size,
                scale: [scale, scale],
                ..BackdropPass::default()
            }
        };
        let scratch = [self.backdrop_textures[0].1, self.backdrop_textures[1].1];
        let mut source = source;
        let mut src = src;
        let mut src_texture_size = src_texture_size;
        for level in 0..levels {
            let dest = scratch[level % 2];
            let dst = [0., 0., (src[2] / 2.).ceil(), (src[3] / 2.).ceil()];
            let p = pass(dst, scratch_size, src, src_texture_size, 2.);
            run_backdrop_pass(
                &mut self.command_encoder,
                self.atlas_sampler,
                &self.pipelines.backdrop_downsample,
                &p,
                source,
                dest,
                false,
                globals,
            );
            source = dest;
            src = dst;
            src_texture_size = scratch_size;
        }
        // The rest of the blur, along x into the other texture and along y back.
        let (low, other) = (scratch[(levels - 1) % 2], scratch[levels % 2]);
        let mut p = pass(src, scratch_size, src, scratch_size, 1.);
        p.sigma_opacity[0] = backdrop_sigma(sigma, levels);
        p.direction = [1., 0.];
        run_backdrop_pass(&mut self.command_encoder, self.atlas_sampler, &self.pipelines.backdrop_blur, &p, low, other, false, globals);
        p.direction = [0., 1.];
        run_backdrop_pass(&mut self.command_encoder, self.atlas_sampler, &self.pipelines.backdrop_blur, &p, other, low, false, globals);
        (low, src, (1usize << levels) as f32)
    }

    /// gpuijs patch: CSS `backdrop-filter`/`filter: blur()`: replaces `backdrop`'s area of
    /// `target` with itself blurred, mixed in at the backdrop's opacity. Its cost barely grows
    /// with the radius: the area is halved until a few texels of blur remain (each halving one
    /// bilinear tap per pixel), blurred there in two 1-D passes, and stretched back over the box.
    fn draw_backdrop(
        &mut self,
        backdrop: &crate::scene::Backdrop,
        target: gpu::TextureView,
        width: f32,
        height: f32,
        globals: GlobalParams,
    ) {
        let area = backdrop.bounds.intersect(&backdrop.content_mask.bounds);
        let (x0, y0) = (
            area.origin.x.0.floor().max(0.),
            area.origin.y.0.floor().max(0.),
        );
        let x1 = (area.origin.x.0 + area.size.width.0).ceil().min(width);
        let y1 = (area.origin.y.0 + area.size.height.0).ceil().min(height);
        let sigma = backdrop.sigma.0;
        if x1 <= x0 || y1 <= y0 || sigma <= 0. {
            return;
        }
        let (low, src, factor) =
            self.blur_to_scratch(target, [x0, y0, x1 - x0, y1 - y0], [width, height], sigma, globals);

        // Back over the box at full size, inside its corners: the area's top-left pixel corner
        // is the first low texel's.
        let scratch_size = [
            self.surface_config.size.width.div_ceil(2).max(1) as f32,
            self.surface_config.size.height.div_ceil(2).max(1) as f32,
        ];
        let mut p = BackdropPass {
            dst_origin: [x0, y0],
            dst_size: [x1 - x0, y1 - y0],
            target_size: [width, height],
            src_origin: [src[0], src[1]],
            src_size: [src[2], src[3]],
            src_texture_size: scratch_size,
            scale: [1. / factor, 1. / factor],
            bounds_origin: [backdrop.bounds.origin.x.0, backdrop.bounds.origin.y.0],
            bounds_size: [backdrop.bounds.size.width.0, backdrop.bounds.size.height.0],
            ..BackdropPass::default()
        };
        let r = &backdrop.corner_radii;
        p.radii_top = [r.top_left.0, r.top_right.0];
        p.radii_bottom = [r.bottom_right.0, r.bottom_left.0];
        // The blur stays inside the nearest clipping ancestor too: a rounded `overflow: hidden`
        // parent clips it at the corners, not just at the rectangle.
        let m = &backdrop.content_mask;
        p.mask_origin = [m.bounds.origin.x.0, m.bounds.origin.y.0];
        p.mask_size = [m.bounds.size.width.0, m.bounds.size.height.0];
        p.mask_radii_top = [m.corner_radii.top_left.0, m.corner_radii.top_right.0];
        p.mask_radii_bottom = [m.corner_radii.bottom_right.0, m.corner_radii.bottom_left.0];
        p.sigma_opacity[1] = backdrop.opacity;
        run_backdrop_pass(
            &mut self.command_encoder,
            self.atlas_sampler,
            &self.pipelines.backdrop_composite,
            &p,
            low,
            target,
            true,
            globals,
        );
    }

    /// Reduce the effects whose cost is dominated by large blur areas on a software rasterizer.
    /// Color filters, transforms, opacity, clipping and blending stay exact; Gaussian blur is
    /// omitted, while box/drop shadows keep their unblurred silhouettes as a lower-cost cue.
    fn degrade_group_effect(
        mut effect: GroupEffect,
        degrade_software_effects: bool,
        needs_blend_isolation: bool,
    ) -> Option<GroupEffect> {
        if degrade_software_effects
            && let Some((filter, _)) = &mut effect.filter
        {
            filter.blur = crate::Pixels::ZERO;
            if let Some(shadow) = &mut filter.drop_shadow {
                shadow.blur = crate::Pixels::ZERO;
            }
            if filter.blur == crate::Pixels::ZERO
                && filter.drop_shadow.is_none()
                && filter.matrix == crate::Filter::IDENTITY.matrix
            {
                effect.filter = None;
            }
        }
        // A group that only blurred its contents has no composite effect left after software
        // degradation. Draw its primitives directly instead of paying for an offscreen copy,
        // unless a blended descendant still needs the group's isolation from outside pixels.
        let identity = effect.opacity == 1.0
            && effect.transform == TransformationMatrix::unit()
            && effect.filter.is_none()
            && effect.clip.is_none()
            && effect.mask.is_none()
            && effect.content_mask.corner_radii == Corners::default()
            && effect.blend == crate::BlendMode::Normal;
        (!(degrade_software_effects && identity && !needs_blend_isolation)).then_some(effect)
    }

    /// Clears the region a group will paint and sample, so its texture can be reused
    /// without a viewport-sized attachment clear.
    fn clear_group_texture_region(
        &mut self,
        effect: &GroupEffect,
        source_depth: usize,
        globals: GlobalParams,
    ) {
        let Some(scissor) = group_source_scissor(effect, self.surface_config.size) else {
            return;
        };
        let (_, view) = self.group_textures[source_depth - 1];
        let width = self.surface_config.size.width as f32;
        let height = self.surface_config.size.height as f32;
        let mut group_locals = GroupSpriteParams::zeroed();
        group_locals.rotation_scale = [1.0, 0.0, 0.0, 1.0];
        group_locals.translation_opacity = [0.0, 0.0, 0.0, 0.0];
        group_locals.mask_origin_size = [0.0, 0.0, width, height];

        let mut pass = self.command_encoder.render(
            "group recycle clear",
            gpu::RenderTargetSet {
                colors: &[gpu::RenderTarget {
                    view,
                    init_op: gpu::InitOp::DontCare,
                    finish_op: gpu::FinishOp::Store,
                }],
                depth_stencil: None,
            },
        );
        let mut encoder = pass.with(&self.pipelines.group_clear);
        encoder.bind(
            0,
            &ShaderGroupSpritesData {
                globals,
                group_locals,
                // The clear fragment samples nothing; these bindings only satisfy the shared layout.
                t_sprite: self.blend_texture.1,
                s_sprite: self.atlas_sampler,
                t_dst: self.blend_texture.1,
                s_dst: self.atlas_sampler,
            },
        );
        encoder.set_scissor_rect(&scissor);
        encoder.draw(0, 4, 0, 1);
    }

    /// gpuijs patch: composites a group's offscreen pixels into `target` with the group's
    /// effect: the transform places them, the color matrix applies CSS `filter`, and the
    /// opacity scales alpha. `source_depth` is the 1-based nesting level the group drew into.
    fn composite_group(
        &mut self,
        effect: GroupEffect,
        source_depth: usize,
        target: gpu::TextureView,
        globals: GlobalParams,
    ) {
        let (_, src_view) = self.group_textures[source_depth - 1];
        let (filter, area) = effect.filter.unwrap_or((crate::Filter::IDENTITY, Bounds::default()));
        // CSS `filter: blur()`: the group's pixels around the box blurred in place, as a
        // backdrop under its box is.
        if filter.blur > crate::Pixels::ZERO {
            let size = self.surface_config.size;
            let blur = crate::scene::Backdrop {
                order: 0,
                bounds: area,
                content_mask: effect.content_mask.clone(),
                corner_radii: Corners::default(),
                sigma: ScaledPixels(filter.blur.0),
                opacity: 1.,
            };
            let (width, height) = (size.width as f32, size.height as f32);
            self.draw_backdrop(&blur, src_view, width, height, globals);
        }
        // CSS `filter: drop-shadow()`: the group's alpha silhouette in the shadow's color,
        // blurred and offset, composited before the group itself.
        if let Some(shadow) = filter.drop_shadow {
            let size = self.surface_config.size;
            let (width, height) = (size.width as f32, size.height as f32);
            let area = area.intersect(&Bounds::new(
                Point::default(),
                crate::size(ScaledPixels(width), ScaledPixels(height)),
            ));
            let (x0, y0) = (area.origin.x.0.floor().max(0.), area.origin.y.0.floor().max(0.));
            let x1 = (area.origin.x.0 + area.size.width.0).ceil().min(width);
            let y1 = (area.origin.y.0 + area.size.height.0).ceil().min(height);
            if x1 > x0 && y1 > y0 {
                let rect = [x0, y0, x1 - x0, y1 - y0];
                let scratch_size = [
                    size.width.div_ceil(2).max(1) as f32,
                    size.height.div_ceil(2).max(1) as f32,
                ];
                let (low, src_rect, factor, low_texture_size) = if shadow.blur.0 > 0. {
                    let (low, src_rect, factor) =
                        self.blur_to_scratch(src_view, rect, [width, height], shadow.blur.0, globals);
                    (low, src_rect, factor, scratch_size)
                } else {
                    (src_view, rect, 1., [width, height])
                };
                let m = &effect.content_mask;
                let mut p = BackdropPass {
                    dst_origin: [x0 + shadow.offset[0], y0 + shadow.offset[1]],
                    dst_size: [rect[2], rect[3]],
                    target_size: [width, height],
                    src_origin: [src_rect[0], src_rect[1]],
                    src_size: [src_rect[2], src_rect[3]],
                    src_texture_size: low_texture_size,
                    scale: [1. / factor, 1. / factor],
                    // The shadow reaches past the box: the discard rectangle is the viewport,
                    // but the shadow stops at the clip active when the group was pushed.
                    bounds_origin: [0., 0.],
                    bounds_size: [width, height],
                    mask_origin: [m.bounds.origin.x.0, m.bounds.origin.y.0],
                    mask_size: [m.bounds.size.width.0, m.bounds.size.height.0],
                    mask_radii_top: [m.corner_radii.top_left.0, m.corner_radii.top_right.0],
                    mask_radii_bottom: [
                        m.corner_radii.bottom_right.0,
                        m.corner_radii.bottom_left.0,
                    ],
                    shadow_rg: {
                        let rgb = shadow.color.to_rgb();
                        [rgb.r, rgb.g]
                    },
                    shadow_ba: {
                        let rgb = shadow.color.to_rgb();
                        [rgb.b, rgb.a]
                    },
                    sigma_opacity: [1., 1.],
                    ..BackdropPass::default()
                };
                run_backdrop_pass(
                    &mut self.command_encoder,
                    self.atlas_sampler,
                    &self.pipelines.backdrop_composite,
                    &p,
                    low,
                    target,
                    true,
                    globals,
                );
            }
        }
        // gpuijs patch: a blended group reads what is below it: copy the target into the
        // blend scratch texture first (1:1 through the backdrop downsample pass), then
        // composite with the replacing blend pipeline.
        let blend = effect.blend;
        let (clip_kind, clip_center, clip_radii, polygon, mask_bounds, mask_dir, mask_stops, mask_positions) =
            group_shape_params(&effect);
        let blended = blend != crate::BlendMode::Normal;
        if blended {
            let (w, h) = (
                self.surface_config.size.width as f32,
                self.surface_config.size.height as f32,
            );
            let copy = BackdropPass {
                dst_origin: [0., 0.],
                dst_size: [w, h],
                target_size: [w, h],
                src_origin: [0., 0.],
                src_size: [w, h],
                src_texture_size: [w, h],
                scale: [1., 1.],
                ..BackdropPass::default()
            };
            run_backdrop_pass(
                &mut self.command_encoder,
                self.atlas_sampler,
                &self.pipelines.backdrop_downsample,
                &copy,
                target,
                self.blend_texture.1,
                false,
                globals,
            );
        }
        let [r, g, b, a] = filter.matrix;
        let group_locals = GroupSpriteParams {
            rotation_scale: [
                effect.transform.rotation_scale[0][0],
                effect.transform.rotation_scale[0][1],
                effect.transform.rotation_scale[1][0],
                effect.transform.rotation_scale[1][1],
            ],
            translation_opacity: [
                effect.transform.translation[0],
                effect.transform.translation[1],
                effect.opacity,
                0.0,
            ],
            rows: [
                [r[0], r[1], r[2], r[3]],
                [g[0], g[1], g[2], g[3]],
                [b[0], b[1], b[2], b[3]],
                [a[0], a[1], a[2], a[3]],
            ],
            offset: [r[4], g[4], b[4], a[4]],
            mask_origin_size: [
                effect.content_mask.bounds.origin.x.0,
                effect.content_mask.bounds.origin.y.0,
                effect.content_mask.bounds.size.width.0,
                effect.content_mask.bounds.size.height.0,
            ],
            mask_radii: [
                effect.content_mask.corner_radii.top_left.0,
                effect.content_mask.corner_radii.top_right.0,
                effect.content_mask.corner_radii.bottom_right.0,
                effect.content_mask.corner_radii.bottom_left.0,
            ],
            clip_kind,
            clip_center,
            clip_radii,
            polygon,
            mask_bounds,
            mask_dir,
            mask_stops,
            mask_positions,
        };
        let mut pass = self.command_encoder.render(
            "group composite",
            gpu::RenderTargetSet {
                colors: &[gpu::RenderTarget {
                    view: target,
                    init_op: gpu::InitOp::Load,
                    finish_op: gpu::FinishOp::Store,
                }],
                depth_stencil: None,
            },
        );
        let mut encoder = pass.with(if blended {
            &self.pipelines.groups_blend
        } else {
            &self.pipelines.groups
        });
        let Some(scissor) = group_output_scissor(&effect, self.surface_config.size) else {
            return;
        };
        encoder.bind(
            0,
            &ShaderGroupSpritesData {
                globals,
                group_locals,
                t_sprite: src_view,
                s_sprite: self.atlas_sampler,
                // Unused unless blended; bound either way so the layout is one.
                t_dst: if blended { self.blend_texture.1 } else { src_view },
                s_dst: self.atlas_sampler,
            },
        );
        encoder.set_scissor_rect(&scissor);
        encoder.draw(0, 4, 0, 1);
    }

    #[cfg(not(target_os = "macos"))]
    fn create_video_surface_texture(&mut self, width: u32, height: u32) -> usize {
        let mut create = |format, width, height, name: &str, view_name: &str| {
            let texture = self.gpu.create_texture(gpu::TextureDesc {
                name,
                format,
                size: gpu::Extent {
                    width,
                    height,
                    depth: 1,
                },
                array_layer_count: 1,
                mip_level_count: 1,
                sample_count: 1,
                dimension: gpu::TextureDimension::D2,
                usage: gpu::TextureUsage::COPY | gpu::TextureUsage::RESOURCE,
                external: None,
            });
            let view = self.gpu.create_texture_view(
                texture,
                gpu::TextureViewDesc {
                    name: view_name,
                    format,
                    dimension: gpu::ViewDimension::D2,
                    subresources: &gpu::TextureSubresources::default(),
                },
            );
            self.command_encoder.init_texture(texture);
            (texture, view)
        };
        let (y_texture, y_view) = create(
            gpu::TextureFormat::R8Unorm,
            width,
            height,
            "video Y plane",
            "video Y plane view",
        );
        let (uv_texture, uv_view) = create(
            gpu::TextureFormat::Rg8Unorm,
            width.div_ceil(2),
            height.div_ceil(2),
            "video UV plane",
            "video UV plane view",
        );
        self.video_surfaces.push(VideoSurfaceTexture {
            width,
            height,
            current_frame: None,
            y_texture,
            y_view,
            uv_texture,
            uv_view,
        });
        self.video_surfaces.len() - 1
    }

    #[cfg(not(target_os = "macos"))]
    fn upload_video_surface(&mut self, index: usize, frame: &VideoFrame, key: VideoFrameKey) {
        let (y_texture, uv_texture) = {
            let entry = &self.video_surfaces[index];
            (entry.y_texture, entry.uv_texture)
        };
        let y_data = self.instance_belt.alloc_bytes(frame.y_plane.as_ref(), &self.gpu);
        let uv_data = self
            .instance_belt
            .alloc_bytes(frame.uv_plane.as_ref(), &self.gpu);
        {
            let mut transfers = self.command_encoder.transfer("video surfaces");
            transfers.copy_buffer_to_texture(
                y_data,
                frame.y_stride as u32,
                y_texture.into(),
                gpu::Extent {
                    width: frame.width,
                    height: frame.height,
                    depth: 1,
                },
            );
            transfers.copy_buffer_to_texture(
                uv_data,
                frame.uv_stride as u32,
                uv_texture.into(),
                gpu::Extent {
                    width: frame.width.div_ceil(2),
                    height: frame.height.div_ceil(2),
                    depth: 1,
                },
            );
        }
        self.video_surfaces[index].current_frame = Some(key);
    }

    /// gpuijs patch: upload every CPU frame before the render pass starts. Texture
    /// creation/upload uses transfer operations that cannot be inserted inside a pass.
    #[cfg(not(target_os = "macos"))]
    fn prepare_video_surfaces(&mut self, scene: &Scene) {
        let mut used = std::collections::HashSet::new();
        for surface in &scene.surfaces {
            let frame = &surface.video_frame;
            let key = frame.key();
            if let Some(index) = self
                .video_surfaces
                .iter()
                .position(|entry| entry.current_frame == Some(key))
            {
                used.insert(index);
                continue;
            }

            let index = self
                .video_surfaces
                .iter()
                .enumerate()
                .find_map(|(index, entry)| {
                    (!used.contains(&index)
                        && entry.width == frame.width
                        && entry.height == frame.height)
                        .then_some(index)
                })
                .unwrap_or_else(|| self.create_video_surface_texture(frame.width, frame.height));
            self.upload_video_surface(index, frame, key);
            used.insert(index);
        }

        if self.video_surfaces.len() > MAX_VIDEO_SURFACE_TEXTURES {
            let removable: Vec<_> = self
                .video_surfaces
                .iter()
                .enumerate()
                .filter_map(|(index, _)| (!used.contains(&index)).then_some(index))
                .collect();
            for index in removable.into_iter().rev() {
                if self.video_surfaces.len() <= MAX_VIDEO_SURFACE_TEXTURES {
                    break;
                }
                let entry = self.video_surfaces.remove(index);
                self.destroy_video_surface_texture(entry);
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn destroy_video_surface_texture(&mut self, entry: VideoSurfaceTexture) {
        self.gpu.destroy_texture_view(entry.y_view);
        self.gpu.destroy_texture(entry.y_texture);
        self.gpu.destroy_texture_view(entry.uv_view);
        self.gpu.destroy_texture(entry.uv_texture);
    }

    pub fn draw(&mut self, scene: &Scene, completion: Option<FrameCompletion>) {
        let prof = std::env::var_os("GPUIJS_PROFILE").is_some();
        let t0 = std::time::Instant::now();

        // gpuijs patch: damage-tracked rendering. The scene goes into the persistent scene
        // texture scissored to what changed, and the texture is copied whole into the
        // swapchain image. The copy is memcpy-cheap even on llvmpipe next to rasterization,
        // and the texture never rotating is what makes partial re-rendering correct at all.
        let viewport = crate::Size {
            width: ScaledPixels(self.surface_config.size.width as f32),
            height: ScaledPixels(self.surface_config.size.height as f32),
        };
        let damage = self
            .damage_enabled
            .then(|| self.damage_tracker.diff(scene, viewport));
        if let Some(crate::scene_damage::Damage::None) = damage {
            if let Some(completion) = completion {
                completion.finish();
            }
            if prof {
                eprintln!("[gpuijs profile] present-detail skipped, no damage");
            }
            return;
        }
        let damage_scissor = match damage {
            Some(crate::scene_damage::Damage::Region(region)) => {
                let full = region.size.width.0 >= viewport.width.0 - 1.0
                    && region.size.height.0 >= viewport.height.0 - 1.0;
                // Group composites write to the target through their own passes with their
                // own scissors; intersecting those with damage is future work, so a frame
                // with groups re-renders whole. It still skips identical frames above.
                let grouped = scene
                    .paint_operations
                    .iter()
                    .any(|op| matches!(op, crate::scene::PaintOperation::StartGroup(..)));
                if full || grouped {
                    None
                } else {
                    Some(gpu::ScissorRect {
                        x: region.origin.x.0.floor().max(0.0) as i32,
                        y: region.origin.y.0.floor().max(0.0) as i32,
                        w: (region.size.width.0.ceil() as u32).max(1),
                        h: (region.size.height.0.ceil() as u32).max(1),
                    })
                }
            }
            _ => None,
        };

        self.command_encoder.start();
        self.atlas.before_frame(&mut self.command_encoder);

        let frame = {
            profiling::scope!("acquire frame");
            self.surface.acquire_frame()
        };
        let t_acquire = t0.elapsed();
        let t1 = std::time::Instant::now();
        self.command_encoder.init_texture(frame.texture());
        // gpuijs patch: offscreen group textures render from their first frame too; they are
        // always cleared before use, so the per-frame transition discarding content is fine.
        for (texture, _) in self.group_textures.iter().copied() {
            self.command_encoder.init_texture(texture);
        }
        for (texture, _) in self.backdrop_textures.iter().copied() {
            self.command_encoder.init_texture(texture);
        }
        self.command_encoder.init_texture(self.blend_texture.0);

        let frame_view = frame.texture_view();
        if self.damage_enabled {
            if !self.scene_texture_initialized {
                self.command_encoder.init_texture(self.scene_texture);
                self.scene_texture_initialized = true;
            }
            self.render_scene(scene, self.scene_texture_view, damage_scissor);
            let mut transfers = self.command_encoder.transfer("scene copy");
            transfers.copy_texture_to_texture(
                self.scene_texture.into(),
                frame.texture().into(),
                self.surface_config.size,
            );
            drop(transfers);
        } else {
            self.render_scene(scene, frame_view, None);
        }
        let t_render = t1.elapsed();
        let t2 = std::time::Instant::now();

        self.command_encoder.present(frame);
        let sync_point = self.gpu.submit(&mut self.command_encoder);
        let t_submit = t2.elapsed();
        let t3 = std::time::Instant::now();
        if let Some(completion) = completion {
            self.track_completion(&sync_point, completion);
        }

        profiling::scope!("finish");
        self.instance_belt.flush(&sync_point);
        self.atlas.after_frame(&sync_point);

        self.wait_for_gpu();
        let t_wait = t3.elapsed();
        if prof {
            eprintln!(
                "[gpuijs profile] present-detail acquire {:.2} render {:.2} submit {:.2} wait {:.2}",
                t_acquire.as_secs_f64() * 1000.,
                t_render.as_secs_f64() * 1000.,
                t_submit.as_secs_f64() * 1000.,
                t_wait.as_secs_f64() * 1000.
            );
        }
        self.last_sync_point = Some(sync_point);
    }

    fn track_completion(&mut self, sync: &gpu::SyncPoint, completion: FrameCompletion) {
        let queue = self.completion_queue.get_or_insert_with(|| {
            let (send, receive) = mpsc::sync_channel::<(gpu::SyncPoint, FrameCompletion)>(4);
            let gpu = self.gpu.clone();
            // Wait independently of subsequent draws. A static window can present one frame
            // and idle immediately, and the render thread must stay free to process input.
            std::thread::spawn(move || {
                for (sync, completion) in receive {
                    if gpu.wait_for(&sync, 2000) {
                        completion.finish();
                    } else {
                        completion.unavailable();
                    }
                }
            });
            send
        });
        if queue.try_send((sync.clone(), completion.clone())).is_err() {
            completion.unavailable();
        }
    }

    /// gpuijs patch: the scene rendering shared by `draw` (into the surface
    /// frame) and `capture_rgba` (into an offscreen texture). `damage_scissor` limits
    /// rasterization to a damaged region of a persistent target: the first pass loads
    /// instead of clearing, and primitives outside the scissor keep their previous pixels.
    /// Callers pass it only for frames without groups, whose composite passes intersect
    /// scissors of their own.
    fn render_scene(
        &mut self,
        scene: &Scene,
        frame_view: gpu::TextureView,
        damage_scissor: Option<gpu::ScissorRect>,
    ) {
        let degrade_software_effects = self.degrade_software_effects;
        let direct_blended_descendants = if degrade_software_effects {
            scene.direct_blended_descendant_mask()
        } else {
            Vec::new()
        };
        #[cfg(not(target_os = "macos"))]
        self.prepare_video_surfaces(scene);

        let globals = GlobalParams {
            viewport_size: [
                self.surface_config.size.width as f32,
                self.surface_config.size.height as f32,
            ],
            premultiplied_alpha: match self.surface.info().alpha {
                gpu::AlphaMode::Ignored | gpu::AlphaMode::PostMultiplied => 0,
                gpu::AlphaMode::PreMultiplied => 1,
            },
            pad: 0,
        };

        let mut pass = self.command_encoder.render(
            "main",
            gpu::RenderTargetSet {
                colors: &[gpu::RenderTarget {
                    view: frame_view,
                    init_op: match damage_scissor {
                        Some(_) => gpu::InitOp::Load,
                        None => gpu::InitOp::Clear(gpu::TextureColor::TransparentBlack),
                    },
                    finish_op: gpu::FinishOp::Store,
                }],
                depth_stencil: None,
            },
        );

        // gpuijs patch: a group's batches draw into the offscreen texture of its nesting level,
        // which is composited into the enclosing group's texture (or the surface) with the
        // group's effect when the group's batches end. Groups nested deeper draw unaffected.
        let mut groups: Vec<(usize, GroupEffect)> = Vec::new();
        let mut current_target = frame_view;
        profiling::scope!("render pass");
        // gpuijs patch: backdrops are drawn between batches, in draw order: each blurs what its
        // group has drawn so far.
        enum Step<'a> {
            Backdrop(&'a crate::scene::Backdrop),
            Batch(PrimitiveBatch<'a>),
        }
        let mut backdrops = scene.backdrops.iter().peekable();
        let mut batches = scene.batches().peekable();
        loop {
            let step = match (backdrops.peek(), batches.peek()) {
                (Some(backdrop), Some(batch)) if backdrop.order <= batch.order() => {
                    Step::Backdrop(backdrops.next().unwrap_or_else(|| unreachable!()))
                }
                (_, Some(_)) => Step::Batch(batches.next().unwrap_or_else(|| unreachable!())),
                (Some(_), None) => Step::Backdrop(backdrops.next().unwrap_or_else(|| unreachable!())),
                (None, None) => break,
            };
            let order = match &step {
                Step::Backdrop(backdrop) => backdrop.order,
                Step::Batch(batch) => batch.order(),
            };
            // gpuijs patch: bring the open group stack to what this step draws under, closing
            // (compositing) ended groups and opening (clearing) started ones.
            let mut next: Vec<(usize, GroupEffect)> = scene
                .groups_at(order)
                .filter_map(|(index, effect)| {
                    let needs_blend_isolation = degrade_software_effects
                        && direct_blended_descendants[index];
                    Self::degrade_group_effect(
                        effect,
                        degrade_software_effects,
                        needs_blend_isolation,
                    )
                    .map(|effect| (index, effect))
                })
                .collect();
            next.truncate(MAX_GROUP_DEPTH);
            if next.iter().map(|g| g.0).ne(groups.iter().map(|g| g.0)) {
                drop(pass);
                let common = groups
                    .iter()
                    .zip(&next)
                    .take_while(|(a, b)| a.0 == b.0)
                    .count();
                while groups.len() > common {
                    let (_, effect) = groups.pop().unwrap_or_else(|| unreachable!());
                    let depth = groups.len();
                    let target = match depth.checked_sub(1) {
                        Some(d) => self.group_textures[d].1,
                        None => frame_view,
                    };
                    self.composite_group(effect, depth + 1, target, globals);
                }
                // Composite and filter passes only sample a group's pre-transform content/filter
                // footprint. Clearing that footprint before the group paints is enough; sibling
                // leftovers outside it are never read.
                for level in groups.len()..next.len() {
                    self.clear_group_texture_region(&next[level].1, level + 1, globals);
                }
                groups = next;
                current_target = match groups.len().checked_sub(1) {
                    Some(d) => self.group_textures[d].1,
                    None => frame_view,
                };
                pass = self.command_encoder.render(
                    "main",
                    gpu::RenderTargetSet {
                        colors: &[gpu::RenderTarget {
                            view: current_target,
                            init_op: gpu::InitOp::Load,
                            finish_op: gpu::FinishOp::Store,
                        }],
                        depth_stencil: None,
                    },
                );
            }
            let batch = match step {
                Step::Batch(batch) => batch,
                Step::Backdrop(backdrop) => {
                    drop(pass);
                    let (width, height) = (
                        self.surface_config.size.width as f32,
                        self.surface_config.size.height as f32,
                    );
                    if !degrade_software_effects {
                        self.draw_backdrop(backdrop, current_target, width, height, globals);
                    }
                    pass = self.command_encoder.render(
                        "main",
                        gpu::RenderTargetSet {
                            colors: &[gpu::RenderTarget {
                                view: current_target,
                                init_op: gpu::InitOp::Load,
                                finish_op: gpu::FinishOp::Store,
                            }],
                            depth_stencil: None,
                        },
                    );
                    continue;
                }
            };
            match batch {
                PrimitiveBatch::Quads(quads) => {
                    let quads: Vec<_> = quads
                        .iter()
                        .cloned()
                        .map(|quad| BladeQuad { quad, pad: 0 })
                        .collect();
                    let instance_buf = unsafe { self.instance_belt.alloc_typed(&quads, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.quads);
                    if let Some(rect) = damage_scissor.as_ref() {
                        encoder.set_scissor_rect(rect);
                    }
                    encoder.bind(
                        0,
                        &ShaderQuadsData {
                            globals,
                            b_quads: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, quads.len() as u32);
                }
                PrimitiveBatch::Shadows(shadows) => {
                    let shadows: Vec<_> = shadows
                        .iter()
                        .cloned()
                        .map(|shadow| {
                            let mut shadow = BladeShadow::from(shadow);
                            if degrade_software_effects {
                                shadow.blur_radius = ScaledPixels(0.0);
                            }
                            shadow
                        })
                        .collect();
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(&shadows, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.shadows);
                    if let Some(rect) = damage_scissor.as_ref() {
                        encoder.set_scissor_rect(rect);
                    }
                    encoder.bind(
                        0,
                        &ShaderShadowsData {
                            globals,
                            b_shadows: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, shadows.len() as u32);
                }
                PrimitiveBatch::Paths(paths) => {
                    let Some(first_path) = paths.first() else {
                        continue;
                    };
                    drop(pass);
                    self.draw_paths_to_intermediate(
                        paths,
                        self.surface_config.size.width as f32,
                        self.surface_config.size.height as f32,
                    );
                    pass = self.command_encoder.render(
                        "main",
                        gpu::RenderTargetSet {
                            colors: &[gpu::RenderTarget {
                                view: current_target,
                                init_op: gpu::InitOp::Load,
                                finish_op: gpu::FinishOp::Store,
                            }],
                            depth_stencil: None,
                        },
                    );
                    let mut encoder = pass.with(&self.pipelines.paths);
                    if let Some(rect) = damage_scissor.as_ref() {
                        encoder.set_scissor_rect(rect);
                    }
                    // When copying paths from the intermediate texture to the drawable,
                    // each pixel must only be copied once, in case of transparent paths.
                    //
                    // If all paths have the same draw order, then their bounds are all
                    // disjoint, so we can copy each path's bounds individually. If this
                    // batch combines different draw orders, we perform a single copy
                    // for a minimal spanning rect.
                    let sprites = if paths.last().unwrap().order == first_path.order {
                        paths
                            .iter()
                            .map(|path| PathSprite {
                                bounds: path.clipped_bounds(),
                            })
                            .collect()
                    } else {
                        let mut bounds = first_path.clipped_bounds();
                        for path in paths.iter().skip(1) {
                            bounds = bounds.union(&path.clipped_bounds());
                        }
                        vec![PathSprite { bounds }]
                    };
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(&sprites, &self.gpu) };
                    encoder.bind(
                        0,
                        &ShaderPathsData {
                            globals,
                            t_sprite: self.path_intermediate_texture_view,
                            s_sprite: self.atlas_sampler,
                            b_path_sprites: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, sprites.len() as u32);
                }
                PrimitiveBatch::Underlines(underlines) => {
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(underlines, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.underlines);
                    if let Some(rect) = damage_scissor.as_ref() {
                        encoder.set_scissor_rect(rect);
                    }
                    encoder.bind(
                        0,
                        &ShaderUnderlinesData {
                            globals,
                            b_underlines: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, underlines.len() as u32);
                }
                PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    sprites,
                } => {
                    let tex_info = self.atlas.get_texture_info(texture_id);
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(sprites, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.mono_sprites);
                    if let Some(rect) = damage_scissor.as_ref() {
                        encoder.set_scissor_rect(rect);
                    }
                    encoder.bind(
                        0,
                        &ShaderMonoSpritesData {
                            globals,
                            gamma_ratios: self.rendering_parameters.gamma_ratios,
                            grayscale_enhanced_contrast: self
                                .rendering_parameters
                                .grayscale_enhanced_contrast,
                            t_sprite: tex_info.raw_view,
                            s_sprite: self.atlas_sampler,
                            b_mono_sprites: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, sprites.len() as u32);
                }
                PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    sprites,
                } => {
                    let tex_info = self.atlas.get_texture_info(texture_id);
                    let sprites: Vec<_> = sprites
                        .iter()
                        .cloned()
                        .map(BladePolychromeSprite::from)
                        .collect();
                    let instance_buf =
                        unsafe { self.instance_belt.alloc_typed(&sprites, &self.gpu) };
                    let mut encoder = pass.with(&self.pipelines.poly_sprites);
                    if let Some(rect) = damage_scissor.as_ref() {
                        encoder.set_scissor_rect(rect);
                    }
                    encoder.bind(
                        0,
                        &ShaderPolySpritesData {
                            globals,
                            t_sprite: tex_info.raw_view,
                            s_sprite: self.atlas_sampler,
                            b_poly_sprites: instance_buf,
                        },
                    );
                    encoder.draw(0, 4, 0, sprites.len() as u32);
                }
                PrimitiveBatch::Surfaces(surfaces) => {
                    let mut _encoder = pass.with(&self.pipelines.surfaces);
                            if let Some(rect) = damage_scissor.as_ref() {
                                _encoder.set_scissor_rect(rect);
                            }

                    for surface in surfaces {
                        #[cfg(not(target_os = "macos"))]
                        {
                            let key = surface.video_frame.key();
                            let Some(entry) = self
                                .video_surfaces
                                .iter()
                                .find(|entry| entry.current_frame == Some(key))
                            else {
                                continue;
                            };
                            _encoder.bind(
                                0,
                                &ShaderSurfacesData {
                                    globals,
                                    surface_locals: SurfaceParams {
                                        bounds: surface.bounds.into(),
                                        content_mask: surface.content_mask.bounds.into(),
                                    },
                                    t_y: entry.y_view,
                                    t_cb_cr: entry.uv_view,
                                    s_surface: self.atlas_sampler,
                                },
                            );
                            _encoder.draw(0, 4, 0, 1);
                        };

                        #[cfg(target_os = "macos")]
                        {
                            let (t_y, t_cb_cr) = unsafe {
                                use core_foundation::base::TCFType as _;
                                use std::ptr;

                                assert_eq!(
                                        surface.image_buffer.get_pixel_format(),
                                        core_video::pixel_buffer::kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
                                    );

                                let y_texture = self
                                    .core_video_texture_cache
                                    .create_texture_from_image(
                                        surface.image_buffer.as_concrete_TypeRef(),
                                        ptr::null(),
                                        metal::MTLPixelFormat::R8Unorm,
                                        surface.image_buffer.get_width_of_plane(0),
                                        surface.image_buffer.get_height_of_plane(0),
                                        0,
                                    )
                                    .unwrap();
                                let cb_cr_texture = self
                                    .core_video_texture_cache
                                    .create_texture_from_image(
                                        surface.image_buffer.as_concrete_TypeRef(),
                                        ptr::null(),
                                        metal::MTLPixelFormat::RG8Unorm,
                                        surface.image_buffer.get_width_of_plane(1),
                                        surface.image_buffer.get_height_of_plane(1),
                                        1,
                                    )
                                    .unwrap();
                                (
                                    gpu::TextureView::from_metal_texture(
                                        &objc2::rc::Retained::retain(
                                            foreign_types::ForeignTypeRef::as_ptr(
                                                y_texture.as_texture_ref(),
                                            )
                                                as *mut objc2::runtime::ProtocolObject<
                                                    dyn objc2_metal::MTLTexture,
                                                >,
                                        )
                                        .unwrap(),
                                        gpu::TexelAspects::COLOR,
                                    ),
                                    gpu::TextureView::from_metal_texture(
                                        &objc2::rc::Retained::retain(
                                            foreign_types::ForeignTypeRef::as_ptr(
                                                cb_cr_texture.as_texture_ref(),
                                            )
                                                as *mut objc2::runtime::ProtocolObject<
                                                    dyn objc2_metal::MTLTexture,
                                                >,
                                        )
                                        .unwrap(),
                                        gpu::TexelAspects::COLOR,
                                    ),
                                )
                            };

                            _encoder.bind(
                                0,
                                &ShaderSurfacesData {
                                    globals,
                                    surface_locals: SurfaceParams {
                                        bounds: surface.bounds.into(),
                                        content_mask: surface.content_mask.bounds.into(),
                                    },
                                    t_y,
                                    t_cb_cr,
                                    s_surface: self.atlas_sampler,
                                },
                            );

                            _encoder.draw(0, 4, 0, 1);
                        }
                    }
                }
            }
        }
        drop(pass);

        // gpuijs patch: groups still open at the last batch composite now.
        while let Some((_, effect)) = groups.pop() {
            let depth = groups.len();
            let target = match depth.checked_sub(1) {
                Some(d) => self.group_textures[d].1,
                None => frame_view,
            };
            self.composite_group(effect, depth + 1, target, globals);
        }

    }

    /// gpuijs patch: renders the scene into an offscreen texture and reads
    /// back its pixels as RGBA8 (un-premultiplied, R/B swapped when the
    /// surface format is BGRA), for in-host frame capture (bench
    /// `screenshot`). Works without presenting, so it also captures while
    /// the window is occluded or on another workspace.
    pub fn capture_rgba(&mut self, scene: &Scene) -> Option<(u32, u32, Vec<u8>)> {
        let size = self.surface_config.size;
        let (width, height) = (size.width, size.height);
        if width == 0 || height == 0 {
            return None;
        }
        let format = self.surface.info().format;
        let texture = self.gpu.create_texture(gpu::TextureDesc {
            name: "capture",
            format,
            size,
            array_layer_count: 1,
            mip_level_count: 1,
            sample_count: 1,
            dimension: gpu::TextureDimension::D2,
            usage: gpu::TextureUsage::TARGET | gpu::TextureUsage::COPY,
            external: None,
        });
        let view = self.gpu.create_texture_view(
            texture,
            gpu::TextureViewDesc {
                name: "capture view",
                format,
                dimension: gpu::ViewDimension::D2,
                subresources: &gpu::TextureSubresources::default(),
            },
        );

        self.command_encoder.start();
        self.atlas.before_frame(&mut self.command_encoder);
        self.command_encoder.init_texture(texture);
        for (t, _) in self.group_textures.iter().copied() {
            self.command_encoder.init_texture(t);
        }
        for (t, _) in self.backdrop_textures.iter().copied() {
            self.command_encoder.init_texture(t);
        }
        self.command_encoder.init_texture(self.blend_texture.0);
        self.render_scene(scene, view, None);

        let row_pitch = width * 4;
        let buffer = self.gpu.create_buffer(gpu::BufferDesc {
            name: "capture readback",
            size: (row_pitch * height) as u64,
            memory: gpu::Memory::Shared,
        });
        {
            let mut transfers = self.command_encoder.transfer("capture");
            transfers.copy_texture_to_buffer(
                texture.into(),
                buffer.into(),
                row_pitch,
                gpu::Extent {
                    width,
                    height,
                    depth: 1,
                },
            );
        }
        let sync_point = self.gpu.submit(&mut self.command_encoder);
        profiling::scope!("finish");
        self.instance_belt.flush(&sync_point);
        self.atlas.after_frame(&sync_point);
        self.gpu.wait_for(&sync_point, MAX_FRAME_TIME_MS);
        self.last_sync_point = Some(sync_point);

        let mut out = vec![0u8; (row_pitch * height) as usize];
        // gpuijs patch: the staging buffer is mapped (Memory::Shared);
        // `data()` asserts non-null.
        unsafe {
            std::ptr::copy_nonoverlapping(buffer.data(), out.as_mut_ptr(), out.len());
        }
        self.gpu.destroy_buffer(buffer);
        self.gpu.destroy_texture_view(view);
        self.gpu.destroy_texture(texture);

        let swap_rb = matches!(
            format,
            gpu::TextureFormat::Bgra8UnormSrgb | gpu::TextureFormat::Bgra8Unorm
        );
        let premultiplied = matches!(self.surface.info().alpha, gpu::AlphaMode::PreMultiplied);
        if swap_rb || premultiplied {
            for px in out.chunks_exact_mut(4) {
                if swap_rb {
                    px.swap(0, 2);
                }
                if premultiplied && px[3] != 0 && px[3] != 255 {
                    let a = px[3] as u32;
                    for c in px.iter_mut().take(3) {
                        *c = ((*c as u32 * 255) / a).min(255) as u8;
                    }
                }
            }
        }
        Some((width, height, out))
    }
}

fn create_path_intermediate_texture(
    gpu: &gpu::Context,
    format: gpu::TextureFormat,
    width: u32,
    height: u32,
) -> (gpu::Texture, gpu::TextureView) {
    let texture = gpu.create_texture(gpu::TextureDesc {
        name: "path intermediate",
        format,
        size: gpu::Extent {
            width,
            height,
            depth: 1,
        },
        array_layer_count: 1,
        mip_level_count: 1,
        sample_count: 1,
        dimension: gpu::TextureDimension::D2,
        usage: gpu::TextureUsage::COPY | gpu::TextureUsage::RESOURCE | gpu::TextureUsage::TARGET,
        external: None,
    });
    let texture_view = gpu.create_texture_view(
        texture,
        gpu::TextureViewDesc {
            name: "path intermediate view",
            format,
            dimension: gpu::ViewDimension::D2,
            subresources: &Default::default(),
        },
    );
    (texture, texture_view)
}

/// gpuijs patch: how many times a blur of standard deviation `sigma` (device pixels) halves
/// its area first: until about 3 texels of blur are left, enough for a smooth Gaussian. At
/// least once (the scratch textures are half size), at most 6 times.
fn backdrop_levels(sigma: f32) -> usize {
    (sigma / 3.).log2().floor().clamp(1., 6.) as usize
}

/// gpuijs patch: the blur left to do after `levels` halvings, in texels of that size. The 2x2
/// averages together are a box `n = 2^levels` pixels wide, whose variance (n² - 1) / 12 comes
/// off the total.
fn backdrop_sigma(sigma: f32, levels: usize) -> f32 {
    let n = (1usize << levels) as f32;
    ((sigma * sigma - (n * n - 1.) / 12.).max(0.) / (n * n))
        .sqrt()
        .max(0.5)
}

/// gpuijs patch: one pass of a backdrop blur: a rectangle of `dest` sampled from `source`.
/// A free function so the encoder and the pipelines borrow disjointly.
fn run_backdrop_pass(
    command_encoder: &mut gpu::CommandEncoder,
    atlas_sampler: gpu::Sampler,
    pipeline: &gpu::RenderPipeline,
    pass: &BackdropPass,
    source: gpu::TextureView,
    dest: gpu::TextureView,
    composite: bool,
    globals: GlobalParams,
) {
    let mut render_pass = command_encoder.render(
        "backdrop",
        gpu::RenderTargetSet {
            colors: &[gpu::RenderTarget {
                view: dest,
                init_op: match composite {
                    true => gpu::InitOp::Load,
                    // Passes read only the rectangles they wrote.
                    false => gpu::InitOp::DontCare,
                },
                finish_op: gpu::FinishOp::Store,
            }],
            depth_stencil: None,
        },
    );
    let mut sub = render_pass.with(pipeline);
    sub.bind(
        0,
        &ShaderBackdropData {
            globals,
            backdrop_locals: *pass,
            t_sprite: source,
            s_sprite: atlas_sampler,
        },
    );
    sub.draw(0, 4, 0, 1);
}

/// gpuijs patch: a viewport-sized texture a group paints into before compositing: renderable
/// and sampleable.
fn create_group_texture(
    gpu: &gpu::Context,
    format: gpu::TextureFormat,
    width: u32,
    height: u32,
) -> (gpu::Texture, gpu::TextureView) {
    let texture = gpu.create_texture(gpu::TextureDesc {
        name: "group offscreen",
        format,
        size: gpu::Extent {
            width,
            height,
            depth: 1,
        },
        array_layer_count: 1,
        mip_level_count: 1,
        sample_count: 1,
        dimension: gpu::TextureDimension::D2,
        usage: gpu::TextureUsage::COPY | gpu::TextureUsage::RESOURCE | gpu::TextureUsage::TARGET,
        external: None,
    });
    let texture_view = gpu.create_texture_view(
        texture,
        gpu::TextureViewDesc {
            name: "group offscreen view",
            format,
            dimension: gpu::ViewDimension::D2,
            subresources: &Default::default(),
        },
    );
    (texture, texture_view)
}

fn create_msaa_texture_if_needed(
    gpu: &gpu::Context,
    format: gpu::TextureFormat,
    width: u32,
    height: u32,
    sample_count: u32,
) -> Option<(gpu::Texture, gpu::TextureView)> {
    if sample_count <= 1 {
        return None;
    }
    let texture_msaa = gpu.create_texture(gpu::TextureDesc {
        name: "path intermediate msaa",
        format,
        size: gpu::Extent {
            width,
            height,
            depth: 1,
        },
        array_layer_count: 1,
        mip_level_count: 1,
        sample_count,
        dimension: gpu::TextureDimension::D2,
        usage: gpu::TextureUsage::TARGET,
        external: None,
    });
    let texture_view_msaa = gpu.create_texture_view(
        texture_msaa,
        gpu::TextureViewDesc {
            name: "path intermediate msaa view",
            format,
            dimension: gpu::ViewDimension::D2,
            subresources: &Default::default(),
        },
    );

    Some((texture_msaa, texture_view_msaa))
}

/// A set of parameters that can be set using a corresponding environment variable.
struct RenderingParameters {
    // Env var: ZED_PATH_SAMPLE_COUNT
    // workaround for https://github.com/zed-industries/zed/issues/26143
    path_sample_count: u32,

    // Env var: ZED_FONTS_GAMMA
    // Allowed range [1.0, 2.2], other values are clipped
    // Default: 1.8
    gamma_ratios: [f32; 4],
    // Env var: ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST
    // Allowed range: [0.0, ..), other values are clipped
    // Default: 1.0
    grayscale_enhanced_contrast: f32,
}

impl RenderingParameters {
    fn from_env(context: &BladeContext) -> Self {
        use std::env;

        let path_sample_count = env::var("ZED_PATH_SAMPLE_COUNT")
            .ok()
            .and_then(|v| v.parse().ok())
            .or_else(|| {
                [4, 2, 1]
                    .into_iter()
                    .find(|&n| (context.gpu.capabilities().sample_count_mask & n) != 0)
            })
            .unwrap_or(1);
        let gamma = env::var("ZED_FONTS_GAMMA")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.8_f32)
            .clamp(1.0, 2.2);
        let gamma_ratios = Self::get_gamma_ratios(gamma);
        let grayscale_enhanced_contrast = env::var("ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1.0_f32)
            .max(0.0);

        Self {
            path_sample_count,
            gamma_ratios,
            grayscale_enhanced_contrast,
        }
    }

    // Gamma ratios for brightening/darkening edges for better contrast
    // https://github.com/microsoft/terminal/blob/1283c0f5b99a2961673249fa77c6b986efb5086c/src/renderer/atlas/dwrite.cpp#L50
    fn get_gamma_ratios(gamma: f32) -> [f32; 4] {
        const GAMMA_INCORRECT_TARGET_RATIOS: [[f32; 4]; 13] = [
            [0.0000 / 4.0, 0.0000 / 4.0, 0.0000 / 4.0, 0.0000 / 4.0], // gamma = 1.0
            [0.0166 / 4.0, -0.0807 / 4.0, 0.2227 / 4.0, -0.0751 / 4.0], // gamma = 1.1
            [0.0350 / 4.0, -0.1760 / 4.0, 0.4325 / 4.0, -0.1370 / 4.0], // gamma = 1.2
            [0.0543 / 4.0, -0.2821 / 4.0, 0.6302 / 4.0, -0.1876 / 4.0], // gamma = 1.3
            [0.0739 / 4.0, -0.3963 / 4.0, 0.8167 / 4.0, -0.2287 / 4.0], // gamma = 1.4
            [0.0933 / 4.0, -0.5161 / 4.0, 0.9926 / 4.0, -0.2616 / 4.0], // gamma = 1.5
            [0.1121 / 4.0, -0.6395 / 4.0, 1.1588 / 4.0, -0.2877 / 4.0], // gamma = 1.6
            [0.1300 / 4.0, -0.7649 / 4.0, 1.3159 / 4.0, -0.3080 / 4.0], // gamma = 1.7
            [0.1469 / 4.0, -0.8911 / 4.0, 1.4644 / 4.0, -0.3234 / 4.0], // gamma = 1.8
            [0.1627 / 4.0, -1.0170 / 4.0, 1.6051 / 4.0, -0.3347 / 4.0], // gamma = 1.9
            [0.1773 / 4.0, -1.1420 / 4.0, 1.7385 / 4.0, -0.3426 / 4.0], // gamma = 2.0
            [0.1908 / 4.0, -1.2652 / 4.0, 1.8650 / 4.0, -0.3476 / 4.0], // gamma = 2.1
            [0.2031 / 4.0, -1.3864 / 4.0, 1.9851 / 4.0, -0.3501 / 4.0], // gamma = 2.2
        ];

        const NORM13: f32 = ((0x10000 as f64) / (255.0 * 255.0) * 4.0) as f32;
        const NORM24: f32 = ((0x100 as f64) / (255.0) * 4.0) as f32;

        let index = ((gamma * 10.0).round() as usize).clamp(10, 22) - 10;
        let ratios = GAMMA_INCORRECT_TARGET_RATIOS[index];

        [
            ratios[0] * NORM13,
            ratios[1] * NORM24,
            ratios[2] * NORM13,
            ratios[3] * NORM24,
        ]
    }
}
