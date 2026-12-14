use std::{
    mem::ManuallyDrop,
    sync::{Arc, OnceLock, mpsc},
    thread,
};

use ::util::ResultExt;
use anyhow::{Context, Result};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0},
        Graphics::{
            Direct3D::*,
            Direct3D11::*,
            DirectComposition::*,
            DirectWrite::*,
            Dxgi::{Common::*, *},
        },
        System::Threading::{CreateEventW, WaitForSingleObject},
    },
    core::Interface,
};

use crate::{
    platform::windows::directx_renderer::shader_resources::{
        RawShaderBytes, ShaderModule, ShaderTarget,
    },
    *,
};

pub(crate) const DISABLE_DIRECT_COMPOSITION: &str = "GPUI_DISABLE_DIRECT_COMPOSITION";
const RENDER_TARGET_FORMAT: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
// This configuration is used for MSAA rendering on paths only, and it's guaranteed to be supported by DirectX 11.
const PATH_MULTISAMPLE_COUNT: u32 = 4;
// gpuijs patch: how deep composited groups may nest before inner ones draw without effects.
const MAX_GROUP_DEPTH: usize = 3;

pub(crate) struct FontInfo {
    pub gamma_ratios: [f32; 4],
    pub grayscale_enhanced_contrast: f32,
}

pub(crate) struct DirectXRenderer {
    hwnd: HWND,
    atlas: Arc<DirectXAtlas>,
    devices: ManuallyDrop<DirectXRendererDevices>,
    resources: ManuallyDrop<DirectXResources>,
    globals: DirectXGlobalElements,
    pipelines: DirectXRenderPipelines,
    direct_composition: Option<DirectComposition>,
    completion: Option<DirectXCompletion>,
    font_info: &'static FontInfo,
    // gpuijs patch: reusable NV12 plane textures for CPU-decoded video surfaces.
    video_surfaces: Vec<DirectXVideoSurfaceTexture>,
}

struct DirectXCompletion {
    context: ID3D11DeviceContext4,
    fence: ID3D11Fence,
    value: u64,
    events: mpsc::Sender<(usize, crate::profile::FrameCompletion)>,
}

impl DirectXCompletion {
    fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Option<Self> {
        let device = device.cast::<ID3D11Device5>().log_err()?;
        let context = context.cast::<ID3D11DeviceContext4>().log_err()?;
        let mut fence = None;
        unsafe {
            device
                .CreateFence(0, D3D11_FENCE_FLAG_NONE, &mut fence)
                .log_err()?;
        }
        let fence = fence?;
        let (events, receive) = mpsc::channel::<(usize, crate::profile::FrameCompletion)>();
        thread::spawn(move || {
            while let Ok((raw, completion)) = receive.recv() {
                let event = HANDLE(raw as _);
                if unsafe { WaitForSingleObject(event, 2000) } == WAIT_OBJECT_0 {
                    completion.finish();
                } else {
                    completion.unavailable();
                }
                unsafe { CloseHandle(event) }.log_err();
            }
        });
        Some(Self {
            context,
            fence,
            value: 0,
            events,
        })
    }

    fn submit(&mut self, completion: crate::profile::FrameCompletion) {
        self.value += 1;
        let value = self.value;
        let Ok(event) = (unsafe { CreateEventW(None, true, false, None) }) else {
            completion.unavailable();
            return;
        };
        let submitted = unsafe { self.context.Signal(&self.fence, value) }
            .and_then(|_| unsafe { self.fence.SetEventOnCompletion(value, event) })
            .is_ok();
        if submitted && self.events.send((event.0 as usize, completion.clone())).is_ok() {
            return;
        }
        unsafe { CloseHandle(event) }.log_err();
        completion.unavailable();
    }
}

/// Direct3D objects
#[derive(Clone)]
pub(crate) struct DirectXRendererDevices {
    pub(crate) adapter: IDXGIAdapter1,
    pub(crate) dxgi_factory: IDXGIFactory6,
    pub(crate) device: ID3D11Device,
    pub(crate) device_context: ID3D11DeviceContext,
    dxgi_device: Option<IDXGIDevice>,
}

struct DirectXResources {
    // Direct3D rendering objects
    swap_chain: IDXGISwapChain1,
    render_target: ManuallyDrop<ID3D11Texture2D>,
    render_target_view: [Option<ID3D11RenderTargetView>; 1],
    // gpuijs patch: offscreen targets composited when a scene group ends.
    group_textures: Vec<GroupTexture>,
    // gpuijs patch: ping-pong half-size scratch textures for downsampled Gaussian blur.
    backdrop_textures: Vec<GroupTexture>,
    // gpuijs patch: full-size immutable copy of the current compositing target.
    target_copy: GroupTexture,

    // Path intermediate textures (with MSAA)
    path_intermediate_texture: ID3D11Texture2D,
    path_intermediate_srv: [Option<ID3D11ShaderResourceView>; 1],
    path_intermediate_msaa_texture: ID3D11Texture2D,
    path_intermediate_msaa_view: [Option<ID3D11RenderTargetView>; 1],

    // Cached window size and viewport
    width: u32,
    height: u32,
    viewport: [D3D11_VIEWPORT; 1],
}

struct DirectXRenderPipelines {
    shadow_pipeline: PipelineState<Shadow>,
    quad_pipeline: PipelineState<Quad>,
    path_rasterization_pipeline: PipelineState<PathRasterizationSprite>,
    path_sprite_pipeline: PipelineState<PathSprite>,
    underline_pipeline: PipelineState<Underline>,
    mono_sprites: PipelineState<MonochromeSprite>,
    poly_sprites: PipelineState<PolychromeSprite>,
    surfaces: PipelineState<SurfaceParams>,
    group_sprites: PipelineState<GroupSprite>,
    group_blend_sprites: PipelineState<GroupSprite>,
    backdrop_downsample: PipelineState<BackdropPass>,
    backdrop_blur: PipelineState<BackdropPass>,
    backdrop_composite: PipelineState<BackdropPass>,
}

struct DirectXGlobalElements {
    global_params_buffer: [Option<ID3D11Buffer>; 1],
    sampler: [Option<ID3D11SamplerState>; 1],
}

struct GroupTexture {
    texture: ID3D11Texture2D,
    render_target_view: [Option<ID3D11RenderTargetView>; 1],
    shader_resource_view: [Option<ID3D11ShaderResourceView>; 1],
}

// gpuijs patch: one reusable pair of NV12 plane textures.
struct DirectXVideoSurfaceTexture {
    width: u32,
    height: u32,
    current_frame: Option<VideoFrameKey>,
    y_texture: ID3D11Texture2D,
    y_view: [Option<ID3D11ShaderResourceView>; 1],
    uv_texture: ID3D11Texture2D,
    uv_view: [Option<ID3D11ShaderResourceView>; 1],
}

const MAX_VIDEO_SURFACE_TEXTURES: usize = 8;

impl GroupTexture {
    fn clone_views(
        &self,
    ) -> (
        [Option<ID3D11RenderTargetView>; 1],
        [Option<ID3D11ShaderResourceView>; 1],
    ) {
        (
            self.render_target_view.clone(),
            self.shader_resource_view.clone(),
        )
    }
}

struct DirectComposition {
    comp_device: IDCompositionDevice,
    comp_target: IDCompositionTarget,
    comp_visual: IDCompositionVisual,
}

impl DirectXRendererDevices {
    pub(crate) fn new(
        directx_devices: &DirectXDevices,
        disable_direct_composition: bool,
    ) -> Result<ManuallyDrop<Self>> {
        let DirectXDevices {
            adapter,
            dxgi_factory,
            device,
            device_context,
        } = directx_devices;
        let dxgi_device = if disable_direct_composition {
            None
        } else {
            Some(device.cast().context("Creating DXGI device")?)
        };

        Ok(ManuallyDrop::new(Self {
            adapter: adapter.clone(),
            dxgi_factory: dxgi_factory.clone(),
            device: device.clone(),
            device_context: device_context.clone(),
            dxgi_device,
        }))
    }
}

impl DirectXRenderer {
    pub(crate) fn new(
        hwnd: HWND,
        directx_devices: &DirectXDevices,
        disable_direct_composition: bool,
    ) -> Result<Self> {
        if disable_direct_composition {
            log::info!("Direct Composition is disabled.");
        }

        let devices = DirectXRendererDevices::new(directx_devices, disable_direct_composition)
            .context("Creating DirectX devices")?;
        let atlas = Arc::new(DirectXAtlas::new(&devices.device, &devices.device_context));

        let resources = DirectXResources::new(&devices, 1, 1, hwnd, disable_direct_composition)
            .context("Creating DirectX resources")?;
        let globals = DirectXGlobalElements::new(&devices.device)
            .context("Creating DirectX global elements")?;
        let pipelines = DirectXRenderPipelines::new(&devices.device)
            .context("Creating DirectX render pipelines")?;

        let direct_composition = if disable_direct_composition {
            None
        } else {
            let composition = DirectComposition::new(devices.dxgi_device.as_ref().unwrap(), hwnd)
                .context("Creating DirectComposition")?;
            composition
                .set_swap_chain(&resources.swap_chain)
                .context("Setting swap chain for DirectComposition")?;
            Some(composition)
        };

        let completion = DirectXCompletion::new(&devices.device, &devices.device_context);
        Ok(DirectXRenderer {
            hwnd,
            atlas,
            devices,
            resources,
            globals,
            pipelines,
            direct_composition,
            completion,
            font_info: Self::get_font_info(),
            video_surfaces: Vec::new(),
        })
    }

    pub(crate) fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.atlas.clone()
    }

    fn pre_draw(&self) -> Result<()> {
        update_buffer(
            &self.devices.device_context,
            self.globals.global_params_buffer[0].as_ref().unwrap(),
            &[GlobalParams {
                gamma_ratios: self.font_info.gamma_ratios,
                viewport_size: [
                    self.resources.viewport[0].Width,
                    self.resources.viewport[0].Height,
                ],
                grayscale_enhanced_contrast: self.font_info.grayscale_enhanced_contrast,
                _pad: 0,
            }],
        )?;
        unsafe {
            self.devices.device_context.ClearRenderTargetView(
                self.resources.render_target_view[0].as_ref().unwrap(),
                &[0.0; 4],
            );
            self.devices
                .device_context
                .OMSetRenderTargets(Some(&self.resources.render_target_view), None);
            self.devices
                .device_context
                .RSSetViewports(Some(&self.resources.viewport));
        }
        Ok(())
    }

    #[inline]
    fn present(&mut self) -> Result<()> {
        let result = unsafe { self.resources.swap_chain.Present(0, DXGI_PRESENT(0)) };
        result.ok().context("Presenting swap chain failed")
    }

    pub(crate) fn handle_device_lost(&mut self, directx_devices: &DirectXDevices) {
        try_to_recover_from_device_lost(
            || {
                self.handle_device_lost_impl(directx_devices)
                    .context("DirectXRenderer handling device lost")
            },
            |_| {},
            || {
                log::error!(
                    "DirectXRenderer failed to recover from device lost after multiple attempts"
                );
                // Do something here?
                // At this point, the device loss is considered unrecoverable.
            },
        );
    }

    fn handle_device_lost_impl(&mut self, directx_devices: &DirectXDevices) -> Result<()> {
        let disable_direct_composition = self.direct_composition.is_none();

        unsafe {
            #[cfg(debug_assertions)]
            report_live_objects(&self.devices.device)
                .context("Failed to report live objects after device lost")
                .log_err();

            ManuallyDrop::drop(&mut self.resources);
            self.devices.device_context.OMSetRenderTargets(None, None);
            self.devices.device_context.ClearState();
            self.devices.device_context.Flush();

            #[cfg(debug_assertions)]
            report_live_objects(&self.devices.device)
                .context("Failed to report live objects after device lost")
                .log_err();

            drop(self.direct_composition.take());
            ManuallyDrop::drop(&mut self.devices);
        }

        let devices = DirectXRendererDevices::new(directx_devices, disable_direct_composition)
            .context("Recreating DirectX devices")?;
        let resources = DirectXResources::new(
            &devices,
            self.resources.width,
            self.resources.height,
            self.hwnd,
            disable_direct_composition,
        )?;
        let globals = DirectXGlobalElements::new(&devices.device)?;
        let pipelines = DirectXRenderPipelines::new(&devices.device)?;

        let direct_composition = if disable_direct_composition {
            None
        } else {
            let composition =
                DirectComposition::new(devices.dxgi_device.as_ref().unwrap(), self.hwnd)?;
            composition.set_swap_chain(&resources.swap_chain)?;
            Some(composition)
        };

        self.atlas
            .handle_device_lost(&devices.device, &devices.device_context);
        self.devices = devices;
        self.resources = resources;
        self.globals = globals;
        self.pipelines = pipelines;
        self.direct_composition = direct_composition;
        self.video_surfaces.clear();

        unsafe {
            self.devices
                .device_context
                .OMSetRenderTargets(Some(&self.resources.render_target_view), None);
        }
        Ok(())
    }

    fn set_render_target(&self, target: &[Option<ID3D11RenderTargetView>; 1]) {
        unsafe {
            self.devices
                .device_context
                .OMSetRenderTargets(Some(target), None);
        }
    }

    fn clear_render_target(&self, target: &[Option<ID3D11RenderTargetView>; 1]) {
        if let Some(target) = target[0].as_ref() {
            unsafe {
                self.devices
                    .device_context
                    .ClearRenderTargetView(target, &[0.0; 4]);
            }
        }
    }

    // gpuijs patch: copy the current compositing target so a shader can read it while
    // the original is written. Group textures are already shader resources, but copying
    // them keeps one simple immutable-source rule for blend and main-target backdrop passes.
    fn copy_target_to_scratch(&self, target_depth: usize) {
        let source = if target_depth == 0 {
            &*self.resources.render_target
        } else {
            &self.resources.group_textures[target_depth - 1].texture
        };
        unsafe {
            self.devices.device_context.OMSetRenderTargets(None, None);
            self.devices
                .device_context
                .CopyResource(&self.resources.target_copy.texture, source);
        }
    }

    fn target_source(
        &self,
        target_depth: usize,
    ) -> [Option<ID3D11ShaderResourceView>; 1] {
        if target_depth == 0 {
            self.resources.target_copy.shader_resource_view.clone()
        } else {
            self.resources.group_textures[target_depth - 1]
                .shader_resource_view
                .clone()
        }
    }

    fn target_view(&self, target_depth: usize) -> [Option<ID3D11RenderTargetView>; 1] {
        if target_depth == 0 {
            self.resources.render_target_view.clone()
        } else {
            self.resources.group_textures[target_depth - 1]
                .render_target_view
                .clone()
        }
    }

    // kind 0: downsample, 1: blur, 2: composite.
    fn run_backdrop_pass(
        &mut self,
        kind: u32,
        pass: &BackdropPass,
        source: &[Option<ID3D11ShaderResourceView>],
        dest: &[Option<ID3D11RenderTargetView>; 1],
        target_size: [f32; 2],
    ) -> Result<()> {
        let viewport = [D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: target_size[0],
            Height: target_size[1],
            MinDepth: 0.0,
            MaxDepth: 1.0,
        }];
        self.set_render_target(dest);
        let data = std::slice::from_ref(pass);
        match kind {
            0 => {
                self.pipelines.backdrop_downsample.update_buffer(
                    &self.devices.device,
                    &self.devices.device_context,
                    data,
                )?;
                self.pipelines.backdrop_downsample.draw_with_texture(
                    &self.devices.device_context,
                    source,
                    &viewport,
                    &self.globals.global_params_buffer,
                    &self.globals.sampler,
                    1,
                )
            }
            1 => {
                self.pipelines.backdrop_blur.update_buffer(
                    &self.devices.device,
                    &self.devices.device_context,
                    data,
                )?;
                self.pipelines.backdrop_blur.draw_with_texture(
                    &self.devices.device_context,
                    source,
                    &viewport,
                    &self.globals.global_params_buffer,
                    &self.globals.sampler,
                    1,
                )
            }
            _ => {
                self.pipelines.backdrop_composite.update_buffer(
                    &self.devices.device,
                    &self.devices.device_context,
                    data,
                )?;
                self.pipelines.backdrop_composite.draw_with_texture(
                    &self.devices.device_context,
                    source,
                    &viewport,
                    &self.globals.global_params_buffer,
                    &self.globals.sampler,
                    1,
                )
            }
        }
    }

    // gpuijs patch: reduce `rect` of a source into the half-size scratch textures and
    // blur it there in two one-dimensional passes. Returns the scratch slot holding the
    // blurred low-resolution image, its rectangle, the downsample factor and scratch size.
    fn blur_to_scratch(
        &mut self,
        source: &[Option<ID3D11ShaderResourceView>; 1],
        rect: [f32; 4],
        source_texture_size: [f32; 2],
        sigma: f32,
    ) -> Result<(usize, [f32; 4], f32, [f32; 2])> {
        let levels = backdrop_levels(sigma);
        let scratch_size = [
            self.resources.width.div_ceil(2).max(1) as f32,
            self.resources.height.div_ceil(2).max(1) as f32,
        ];
        let mut source = source.clone();
        let mut src = rect;
        let mut src_texture_size = source_texture_size;
        for level in 0..levels {
            let dest_index = level % 2;
            let dest = self.resources.backdrop_textures[dest_index]
                .render_target_view
                .clone();
            let dst = [0., 0., (src[2] / 2.).ceil(), (src[3] / 2.).ceil()];
            let pass = backdrop_pass(dst, scratch_size, src, src_texture_size, 2.);
            self.run_backdrop_pass(0, &pass, &source, &dest, scratch_size)?;
            source = self.resources.backdrop_textures[dest_index]
                .shader_resource_view
                .clone();
            src = dst;
            src_texture_size = scratch_size;
        }

        let low_index = (levels - 1) % 2;
        let other_index = levels % 2;
        let low = self.resources.backdrop_textures[low_index].clone_views();
        let other = self.resources.backdrop_textures[other_index].clone_views();
        let mut pass = backdrop_pass(src, scratch_size, src, scratch_size, 1.);
        pass.sigma_opacity = [backdrop_sigma(sigma, levels), 1., 0., 0.];
        pass.direction = [1., 0., 0., 0.];
        self.run_backdrop_pass(1, &pass, &low.1, &other.0, scratch_size)?;
        pass.direction = [0., 1., 0., 0.];
        self.run_backdrop_pass(1, &pass, &other.1, &low.0, scratch_size)?;
        Ok((low_index, src, (1usize << levels) as f32, scratch_size))
    }

    // gpuijs patch: CSS `backdrop-filter: blur()`, or the same multipass blur applied
    // in-place to a group for CSS `filter: blur()`.
    fn draw_backdrop(&mut self, backdrop: &crate::scene::Backdrop, target_depth: usize) -> Result<()> {
        let width = self.resources.width as f32;
        let height = self.resources.height as f32;
        let area = backdrop.bounds.intersect(&backdrop.content_mask.bounds);
        let (x0, y0) = (
            area.origin.x.0.floor().max(0.),
            area.origin.y.0.floor().max(0.),
        );
        let x1 = (area.origin.x.0 + area.size.width.0).ceil().min(width);
        let y1 = (area.origin.y.0 + area.size.height.0).ceil().min(height);
        let sigma = backdrop.sigma.0;
        if x1 <= x0 || y1 <= y0 || sigma <= 0. {
            return Ok(());
        }

        if target_depth == 0 {
            self.copy_target_to_scratch(target_depth);
        }
        let initial_source = self.target_source(target_depth);
        let rect = [x0, y0, x1 - x0, y1 - y0];
        let (low_index, src_rect, factor, scratch_size) =
            self.blur_to_scratch(&initial_source, rect, [width, height], sigma)?;
        let low_source = self.resources.backdrop_textures[low_index]
            .shader_resource_view
            .clone();
        let target = self.target_view(target_depth);
        let radii = &backdrop.corner_radii;
        let mask = &backdrop.content_mask;
        let mut pass = backdrop_pass(rect, [width, height], src_rect, scratch_size, 1. / factor);
        pass.bounds = [
            backdrop.bounds.origin.x.0,
            backdrop.bounds.origin.y.0,
            backdrop.bounds.size.width.0,
            backdrop.bounds.size.height.0,
        ];
        pass.radii = [
            radii.top_left.0,
            radii.top_right.0,
            radii.bottom_right.0,
            radii.bottom_left.0,
        ];
        pass.mask = [
            mask.bounds.origin.x.0,
            mask.bounds.origin.y.0,
            mask.bounds.size.width.0,
            mask.bounds.size.height.0,
        ];
        pass.mask_radii = [
            mask.corner_radii.top_left.0,
            mask.corner_radii.top_right.0,
            mask.corner_radii.bottom_right.0,
            mask.corner_radii.bottom_left.0,
        ];
        pass.sigma_opacity = [0., backdrop.opacity, 0., 0.];
        self.run_backdrop_pass(2, &pass, &low_source, &target, [width, height])
    }

    // gpuijs patch: composite one offscreen group into its enclosing target, including
    // filter blur/drop-shadow, clip-path, mask-image, mix-blend-mode and transforms.
    fn composite_group(
        &mut self,
        effect: GroupEffect,
        source_depth: usize,
        target: &[Option<ID3D11RenderTargetView>; 1],
    ) -> Result<()> {
        let Some(source) = self
            .resources
            .group_textures
            .get(source_depth - 1)
            .map(|texture| texture.shader_resource_view.clone())
        else {
            return Ok(());
        };
        let (filter, area) = effect
            .filter
            .unwrap_or((crate::Filter::IDENTITY, Bounds::default()));
        let width = self.resources.width as f32;
        let height = self.resources.height as f32;

        // CSS `filter: blur()`: blur the group's offscreen pixels in place before compositing.
        if filter.blur > crate::Pixels::ZERO {
            let blur = crate::scene::Backdrop {
                order: 0,
                bounds: area,
                content_mask: effect.content_mask.clone(),
                corner_radii: crate::Corners::default(),
                sigma: ScaledPixels(filter.blur.0),
                opacity: 1.,
            };
            self.draw_backdrop(&blur, source_depth)?;
        }

        // CSS `filter: drop-shadow()`: composite the silhouette under the group itself.
        if let Some(shadow) = filter.drop_shadow {
            let viewport = Bounds::new(
                Point::default(),
                crate::size(ScaledPixels(width), ScaledPixels(height)),
            );
            let shadow_area = area.intersect(&viewport);
            let (x0, y0) = (
                shadow_area.origin.x.0.floor().max(0.),
                shadow_area.origin.y.0.floor().max(0.),
            );
            let x1 = (shadow_area.origin.x.0 + shadow_area.size.width.0)
                .ceil()
                .min(width);
            let y1 = (shadow_area.origin.y.0 + shadow_area.size.height.0)
                .ceil()
                .min(height);
            if x1 > x0 && y1 > y0 {
                let rect = [x0, y0, x1 - x0, y1 - y0];
                let (shadow_source, src_rect, factor, texture_size) = if shadow.blur.0 > 0. {
                    let (low, src_rect, factor, scratch_size) =
                        self.blur_to_scratch(&source, rect, [width, height], shadow.blur.0)?;
                    (
                        self.resources.backdrop_textures[low]
                            .shader_resource_view
                            .clone(),
                        src_rect,
                        factor,
                        scratch_size,
                    )
                } else {
                    (source.clone(), rect, 1., [width, height])
                };
                let rgb = shadow.color.to_rgb();
                let mask = &effect.content_mask;
                let mut pass = backdrop_pass(
                    [
                        x0 + shadow.offset[0],
                        y0 + shadow.offset[1],
                        rect[2],
                        rect[3],
                    ],
                    [width, height],
                    src_rect,
                    texture_size,
                    1. / factor,
                );
                pass.bounds = [0., 0., width, height];
                pass.mask = [
                    mask.bounds.origin.x.0,
                    mask.bounds.origin.y.0,
                    mask.bounds.size.width.0,
                    mask.bounds.size.height.0,
                ];
                pass.mask_radii = [
                    mask.corner_radii.top_left.0,
                    mask.corner_radii.top_right.0,
                    mask.corner_radii.bottom_right.0,
                    mask.corner_radii.bottom_left.0,
                ];
                pass.shadow_color = [rgb.r, rgb.g, rgb.b, rgb.a];
                pass.sigma_opacity = [1., 1., 0., 0.];
                self.run_backdrop_pass(2, &pass, &shadow_source, target, [width, height])?;
            }
        }

        let target_depth = source_depth - 1;
        let blended = effect.blend != crate::BlendMode::Normal;
        if blended {
            self.copy_target_to_scratch(target_depth);
        }
        let (
            clip_kind,
            clip_center,
            clip_radii,
            polygon,
            mask_bounds,
            mask_dir,
            mask_stops,
            mask_positions,
        ) = group_shape_params(&effect);
        let [r, g, b, a] = filter.matrix;
        let sprite = GroupSprite {
            transformation: effect.transform,
            opacity: effect.opacity,
            pad0: 0.0,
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
            viewport_size: [width, height, 0., 0.],
        };
        self.set_render_target(target);
        let pipeline = if blended {
            &mut self.pipelines.group_blend_sprites
        } else {
            &mut self.pipelines.group_sprites
        };
        pipeline.update_buffer(
            &self.devices.device,
            &self.devices.device_context,
            &[sprite],
        )?;
        pipeline.draw_with_extra_texture(
            &self.devices.device_context,
            &source,
            if blended {
                Some(&self.resources.target_copy.shader_resource_view)
            } else {
                None
            },
            &self.resources.viewport,
            &self.globals.global_params_buffer,
            &self.globals.sampler,
            1,
        )
    }

    fn draw_scene(&mut self, scene: &Scene) -> Result<()> {
        self.pre_draw()?;
        let main_target = self.resources.render_target_view.clone();
        let mut current_target = main_target.clone();
        let mut groups: Vec<(usize, GroupEffect)> = Vec::new();

        // gpuijs patch: backdrops are drawn between batches, in draw order: each blurs
        // what its group has drawn so far.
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
                (Some(_), None) => {
                    Step::Backdrop(backdrops.next().unwrap_or_else(|| unreachable!()))
                }
                (None, None) => break,
            };
            let order = match &step {
                Step::Backdrop(backdrop) => backdrop.order,
                Step::Batch(batch) => batch.order(),
            };

            // gpuijs patch: batches are split at group boundaries. Before drawing one,
            // close any groups that ended and clear any levels that start here.
            let mut next: Vec<(usize, GroupEffect)> = scene.groups_at(order).collect();
            next.truncate(MAX_GROUP_DEPTH);
            if next.iter().map(|group| group.0).ne(groups.iter().map(|group| group.0)) {
                let common = groups
                    .iter()
                    .zip(&next)
                    .take_while(|(a, b)| a.0 == b.0)
                    .count();
                while groups.len() > common {
                    let (_, effect) = groups.pop().unwrap_or_else(|| unreachable!());
                    let depth = groups.len();
                    let target = match depth.checked_sub(1) {
                        Some(d) => self.resources.group_textures[d].render_target_view.clone(),
                        None => main_target.clone(),
                    };
                    self.composite_group(effect, depth + 1, &target)?;
                }
                for depth in groups.len()..next.len() {
                    let target = self.resources.group_textures[depth].render_target_view.clone();
                    self.clear_render_target(&target);
                }
                groups = next;
                current_target = match groups.len().checked_sub(1) {
                    Some(d) => self.resources.group_textures[d].render_target_view.clone(),
                    None => main_target.clone(),
                };
                self.set_render_target(&current_target);
            }

            let batch = match step {
                Step::Batch(batch) => batch,
                Step::Backdrop(backdrop) => {
                    self.draw_backdrop(backdrop, groups.len())?;
                    self.set_render_target(&current_target);
                    continue;
                }
            };
            match batch {
                PrimitiveBatch::Shadows(shadows) => self.draw_shadows(shadows),
                PrimitiveBatch::Quads(quads) => self.draw_quads(quads),
                PrimitiveBatch::Paths(paths) => {
                    self.draw_paths_to_intermediate(paths)?;
                    self.set_render_target(&current_target);
                    self.draw_paths_from_intermediate(paths)
                }
                PrimitiveBatch::Underlines(underlines) => self.draw_underlines(underlines),
                PrimitiveBatch::MonochromeSprites {
                    texture_id,
                    sprites,
                } => self.draw_monochrome_sprites(texture_id, sprites),
                PrimitiveBatch::PolychromeSprites {
                    texture_id,
                    sprites,
                } => self.draw_polychrome_sprites(texture_id, sprites),
                PrimitiveBatch::Surfaces(surfaces) => self.draw_surfaces(surfaces),
            }.context(format!("scene too large: {} paths, {} shadows, {} quads, {} underlines, {} mono, {} poly, {} surfaces",
                    scene.paths.len(),
                    scene.shadows.len(),
                    scene.quads.len(),
                    scene.underlines.len(),
                    scene.monochrome_sprites.len(),
                    scene.polychrome_sprites.len(),
                    scene.surfaces.len(),))?;
        }
        while let Some((_, effect)) = groups.pop() {
            let depth = groups.len();
            let target = match depth.checked_sub(1) {
                Some(d) => self.resources.group_textures[d].render_target_view.clone(),
                None => main_target.clone(),
            };
            self.composite_group(effect, depth + 1, &target)?;
        }
        self.set_render_target(&main_target);
        Ok(())
    }

    pub(crate) fn draw(&mut self, scene: &Scene) -> Result<()> {
        self.draw_scene(scene)?;
        self.present()
    }

    // gpuijs patch: report when the submitted Direct3D work reaches the GPU fence.
    pub(crate) fn draw_with_completion(
        &mut self,
        scene: &Scene,
        completion: crate::profile::FrameCompletion,
    ) -> Result<()> {
        self.draw_scene(scene)?;
        self.present()?;
        if let Some(tracker) = &mut self.completion {
            tracker.submit(completion);
        } else {
            completion.unavailable();
        }
        Ok(())
    }

    /// gpuijs patch: renders without presenting and reads the swap-chain
    /// render target back as RGBA8 for in-host frame capture.
    pub(crate) fn capture_rgba(&mut self, scene: &Scene) -> Option<(u32, u32, Vec<u8>)> {
        match self.capture_rgba_impl(scene) {
            Ok(frame) => Some(frame),
            Err(error) => {
                log::error!("DirectX frame capture failed: {error:?}");
                None
            }
        }
    }

    fn capture_rgba_impl(&mut self, scene: &Scene) -> Result<(u32, u32, Vec<u8>)> {
        self.draw_scene(scene)?;
        let width = self.resources.width;
        let height = self.resources.height;
        anyhow::ensure!(width > 0 && height > 0, "empty render target");

        let staging = unsafe {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: RENDER_TARGET_FORMAT,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut texture = None;
            self.devices
                .device
                .CreateTexture2D(&desc, None, Some(&mut texture))
                .context("Creating capture staging texture")?;
            texture.context("Creating capture staging texture")?
        };

        unsafe {
            self.devices
                .device_context
                .CopyResource(&staging, &*self.resources.render_target);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.devices
                .device_context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .context("Mapping capture staging texture")?;
            if mapped.pData.is_null() {
                self.devices.device_context.Unmap(&staging, 0);
                anyhow::bail!("capture staging texture mapped null");
            }
            let row_bytes = width as usize * 4;
            let mut out = vec![0u8; row_bytes * height as usize];
            for y in 0..height as usize {
                let src = (mapped.pData as *const u8).add(y * mapped.RowPitch as usize);
                let dst = out.as_mut_ptr().add(y * row_bytes);
                std::ptr::copy_nonoverlapping(src, dst, row_bytes);
            }
            self.devices.device_context.Unmap(&staging, 0);

            for px in out.chunks_exact_mut(4) {
                px.swap(0, 2); // BGRA render target -> RGBA PNG pixels
                if px[3] != 0 && px[3] != 255 {
                    let a = px[3] as u32;
                    for c in px.iter_mut().take(3) {
                        *c = ((*c as u32 * 255) / a).min(255) as u8;
                    }
                }
            }
            Ok((width, height, out))
        }
    }

    pub(crate) fn resize(&mut self, new_size: Size<DevicePixels>) -> Result<()> {
        let width = new_size.width.0.max(1) as u32;
        let height = new_size.height.0.max(1) as u32;
        if self.resources.width == width && self.resources.height == height {
            return Ok(());
        }
        self.resources.width = width;
        self.resources.height = height;

        // Clear the render target before resizing
        unsafe { self.devices.device_context.OMSetRenderTargets(None, None) };
        unsafe { ManuallyDrop::drop(&mut self.resources.render_target) };
        drop(self.resources.render_target_view[0].take().unwrap());

        // Resizing the swap chain requires a call to the underlying DXGI adapter, which can return the device removed error.
        // The app might have moved to a monitor that's attached to a different graphics device.
        // When a graphics device is removed or reset, the desktop resolution often changes, resulting in a window size change.
        // But here we just return the error, because we are handling device lost scenarios elsewhere.
        unsafe {
            self.resources
                .swap_chain
                .ResizeBuffers(
                    BUFFER_COUNT as u32,
                    width,
                    height,
                    RENDER_TARGET_FORMAT,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
                .context("Failed to resize swap chain")?;
        }

        self.resources
            .recreate_resources(&self.devices, width, height)?;
        unsafe {
            self.devices
                .device_context
                .OMSetRenderTargets(Some(&self.resources.render_target_view), None);
        }

        Ok(())
    }

    fn draw_shadows(&mut self, shadows: &[Shadow]) -> Result<()> {
        if shadows.is_empty() {
            return Ok(());
        }
        self.pipelines.shadow_pipeline.update_buffer(
            &self.devices.device,
            &self.devices.device_context,
            shadows,
        )?;
        self.pipelines.shadow_pipeline.draw(
            &self.devices.device_context,
            &self.resources.viewport,
            &self.globals.global_params_buffer,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
            4,
            shadows.len() as u32,
        )
    }

    fn draw_quads(&mut self, quads: &[Quad]) -> Result<()> {
        if quads.is_empty() {
            return Ok(());
        }
        self.pipelines.quad_pipeline.update_buffer(
            &self.devices.device,
            &self.devices.device_context,
            quads,
        )?;
        self.pipelines.quad_pipeline.draw(
            &self.devices.device_context,
            &self.resources.viewport,
            &self.globals.global_params_buffer,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
            4,
            quads.len() as u32,
        )
    }

    fn draw_paths_to_intermediate(&mut self, paths: &[Path<ScaledPixels>]) -> Result<()> {
        if paths.is_empty() {
            return Ok(());
        }

        // Clear intermediate MSAA texture
        unsafe {
            self.devices.device_context.ClearRenderTargetView(
                self.resources.path_intermediate_msaa_view[0]
                    .as_ref()
                    .unwrap(),
                &[0.0; 4],
            );
            // Set intermediate MSAA texture as render target
            self.devices
                .device_context
                .OMSetRenderTargets(Some(&self.resources.path_intermediate_msaa_view), None);
        }

        // Collect all vertices and sprites for a single draw call
        let mut vertices = Vec::new();

        for path in paths {
            vertices.extend(path.vertices.iter().map(|v| PathRasterizationSprite {
                xy_position: v.xy_position,
                st_position: v.st_position,
                color: path.color,
                bounds: path.clipped_bounds(),
            }));
        }

        self.pipelines.path_rasterization_pipeline.update_buffer(
            &self.devices.device,
            &self.devices.device_context,
            &vertices,
        )?;
        self.pipelines.path_rasterization_pipeline.draw(
            &self.devices.device_context,
            &self.resources.viewport,
            &self.globals.global_params_buffer,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
            vertices.len() as u32,
            1,
        )?;

        // Resolve MSAA to non-MSAA intermediate texture
        unsafe {
            self.devices.device_context.ResolveSubresource(
                &self.resources.path_intermediate_texture,
                0,
                &self.resources.path_intermediate_msaa_texture,
                0,
                RENDER_TARGET_FORMAT,
            );
            // Restore main render target
            self.devices
                .device_context
                .OMSetRenderTargets(Some(&self.resources.render_target_view), None);
        }

        Ok(())
    }

    fn draw_paths_from_intermediate(&mut self, paths: &[Path<ScaledPixels>]) -> Result<()> {
        let Some(first_path) = paths.first() else {
            return Ok(());
        };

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
                .collect::<Vec<_>>()
        } else {
            let mut bounds = first_path.clipped_bounds();
            for path in paths.iter().skip(1) {
                bounds = bounds.union(&path.clipped_bounds());
            }
            vec![PathSprite { bounds }]
        };

        self.pipelines.path_sprite_pipeline.update_buffer(
            &self.devices.device,
            &self.devices.device_context,
            &sprites,
        )?;

        // Draw the sprites with the path texture
        self.pipelines.path_sprite_pipeline.draw_with_texture(
            &self.devices.device_context,
            &self.resources.path_intermediate_srv,
            &self.resources.viewport,
            &self.globals.global_params_buffer,
            &self.globals.sampler,
            sprites.len() as u32,
        )
    }

    fn draw_underlines(&mut self, underlines: &[Underline]) -> Result<()> {
        if underlines.is_empty() {
            return Ok(());
        }
        self.pipelines.underline_pipeline.update_buffer(
            &self.devices.device,
            &self.devices.device_context,
            underlines,
        )?;
        self.pipelines.underline_pipeline.draw(
            &self.devices.device_context,
            &self.resources.viewport,
            &self.globals.global_params_buffer,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
            4,
            underlines.len() as u32,
        )
    }

    fn draw_monochrome_sprites(
        &mut self,
        texture_id: AtlasTextureId,
        sprites: &[MonochromeSprite],
    ) -> Result<()> {
        if sprites.is_empty() {
            return Ok(());
        }
        self.pipelines.mono_sprites.update_buffer(
            &self.devices.device,
            &self.devices.device_context,
            sprites,
        )?;
        let texture_view = self.atlas.get_texture_view(texture_id);
        self.pipelines.mono_sprites.draw_with_texture(
            &self.devices.device_context,
            &texture_view,
            &self.resources.viewport,
            &self.globals.global_params_buffer,
            &self.globals.sampler,
            sprites.len() as u32,
        )
    }

    fn draw_polychrome_sprites(
        &mut self,
        texture_id: AtlasTextureId,
        sprites: &[PolychromeSprite],
    ) -> Result<()> {
        if sprites.is_empty() {
            return Ok(());
        }
        self.pipelines.poly_sprites.update_buffer(
            &self.devices.device,
            &self.devices.device_context,
            sprites,
        )?;
        let texture_view = self.atlas.get_texture_view(texture_id);
        self.pipelines.poly_sprites.draw_with_texture(
            &self.devices.device_context,
            &texture_view,
            &self.resources.viewport,
            &self.globals.global_params_buffer,
            &self.globals.sampler,
            sprites.len() as u32,
        )
    }

    // gpuijs patch: reuse or create a texture pair sized for `frame`, then upload its
    // NV12 planes when the immutable frame identity changes.
    fn ensure_video_surface(&mut self, frame: &VideoFrame) -> Result<usize> {
        let key = frame.key();
        if let Some(index) = self
            .video_surfaces
            .iter()
            .position(|entry| entry.current_frame == Some(key))
        {
            return Ok(index);
        }

        let index = if let Some(index) = self
            .video_surfaces
            .iter()
            .position(|entry| entry.width == frame.width() && entry.height == frame.height())
        {
            index
        } else {
            let entry = create_video_surface_texture(
                &self.devices.device,
                frame.width(),
                frame.height(),
            )?;
            if self.video_surfaces.len() >= MAX_VIDEO_SURFACE_TEXTURES {
                self.video_surfaces.remove(0);
            }
            self.video_surfaces.push(entry);
            self.video_surfaces.len() - 1
        };

        self.upload_video_surface(index, frame, key)?;
        Ok(index)
    }

    fn upload_video_surface(
        &mut self,
        index: usize,
        frame: &VideoFrame,
        key: VideoFrameKey,
    ) -> Result<()> {
        let (y_texture, uv_texture) = {
            let entry = &self.video_surfaces[index];
            (entry.y_texture.clone(), entry.uv_texture.clone())
        };
        unsafe {
            self.devices.device_context.UpdateSubresource(
                &y_texture,
                0,
                None,
                frame.y_plane.as_ptr() as _,
                frame.y_stride as u32,
                0,
            );
            self.devices.device_context.UpdateSubresource(
                &uv_texture,
                0,
                None,
                frame.uv_plane.as_ptr() as _,
                frame.uv_stride as u32,
                0,
            );
        }
        self.video_surfaces[index].current_frame = Some(key);
        Ok(())
    }

    fn draw_surfaces(&mut self, surfaces: &[PaintSurface]) -> Result<()> {
        for surface in surfaces {
            let frame = &surface.video_frame;
            let index = self.ensure_video_surface(frame)?;
            let (y_view, uv_view) = {
                let entry = &self.video_surfaces[index];
                (entry.y_view.clone(), entry.uv_view.clone())
            };
            let textures = [y_view[0].clone(), None, uv_view[0].clone()];
            let params = SurfaceParams {
                bounds: surface.bounds,
                content_mask: surface.content_mask.bounds,
            };
            self.pipelines.surfaces.update_buffer(
                &self.devices.device,
                &self.devices.device_context,
                &[params],
            )?;
            self.pipelines.surfaces.draw_with_pixel_textures(
                &self.devices.device_context,
                &textures,
                &self.resources.viewport,
                &self.globals.global_params_buffer,
                &self.globals.sampler,
                1,
            )?;
        }
        Ok(())
    }

    pub(crate) fn gpu_specs(&self) -> Result<GpuSpecs> {
        let desc = unsafe { self.devices.adapter.GetDesc1() }?;
        let is_software_emulated = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
        let device_name = String::from_utf16_lossy(&desc.Description)
            .trim_matches(char::from(0))
            .to_string();
        let driver_name = match desc.VendorId {
            0x10DE => "NVIDIA Corporation".to_string(),
            0x1002 => "AMD Corporation".to_string(),
            0x8086 => "Intel Corporation".to_string(),
            id => format!("Unknown Vendor (ID: {:#X})", id),
        };
        let driver_version = match desc.VendorId {
            0x10DE => nvidia::get_driver_version(),
            0x1002 => amd::get_driver_version(),
            // For Intel and other vendors, we use the DXGI API to get the driver version.
            _ => dxgi::get_driver_version(&self.devices.adapter),
        }
        .context("Failed to get gpu driver info")
        .log_err()
        .unwrap_or("Unknown Driver".to_string());
        Ok(GpuSpecs {
            is_software_emulated,
            device_name,
            driver_name,
            driver_info: driver_version,
        })
    }

    pub(crate) fn get_font_info() -> &'static FontInfo {
        static CACHED_FONT_INFO: OnceLock<FontInfo> = OnceLock::new();
        CACHED_FONT_INFO.get_or_init(|| unsafe {
            let factory: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).unwrap();
            let render_params: IDWriteRenderingParams1 =
                factory.CreateRenderingParams().unwrap().cast().unwrap();
            FontInfo {
                gamma_ratios: Self::get_gamma_ratios(render_params.GetGamma()),
                grayscale_enhanced_contrast: render_params.GetGrayscaleEnhancedContrast(),
            }
        })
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

impl DirectXResources {
    pub fn new(
        devices: &DirectXRendererDevices,
        width: u32,
        height: u32,
        hwnd: HWND,
        disable_direct_composition: bool,
    ) -> Result<ManuallyDrop<Self>> {
        let swap_chain = if disable_direct_composition {
            create_swap_chain(&devices.dxgi_factory, &devices.device, hwnd, width, height)?
        } else {
            create_swap_chain_for_composition(
                &devices.dxgi_factory,
                &devices.device,
                width,
                height,
            )?
        };

        let (
            render_target,
            render_target_view,
            path_intermediate_texture,
            path_intermediate_srv,
            path_intermediate_msaa_texture,
            path_intermediate_msaa_view,
            viewport,
        ) = create_resources(devices, &swap_chain, width, height)?;
        let group_textures = create_group_textures(&devices.device, width, height)?;
        let (backdrop_textures, target_copy) = create_effect_textures(&devices.device, width, height)?;
        set_rasterizer_state(&devices.device, &devices.device_context)?;

        Ok(ManuallyDrop::new(Self {
            swap_chain,
            render_target,
            render_target_view,
            group_textures,
            backdrop_textures,
            target_copy,
            path_intermediate_texture,
            path_intermediate_msaa_texture,
            path_intermediate_msaa_view,
            path_intermediate_srv,
            viewport,
            width,
            height,
        }))
    }

    #[inline]
    fn recreate_resources(
        &mut self,
        devices: &DirectXRendererDevices,
        width: u32,
        height: u32,
    ) -> Result<()> {
        let (
            render_target,
            render_target_view,
            path_intermediate_texture,
            path_intermediate_srv,
            path_intermediate_msaa_texture,
            path_intermediate_msaa_view,
            viewport,
        ) = create_resources(devices, &self.swap_chain, width, height)?;
        self.render_target = render_target;
        self.render_target_view = render_target_view;
        self.group_textures = create_group_textures(&devices.device, width, height)?;
        let (backdrop_textures, target_copy) = create_effect_textures(&devices.device, width, height)?;
        self.backdrop_textures = backdrop_textures;
        self.target_copy = target_copy;
        self.path_intermediate_texture = path_intermediate_texture;
        self.path_intermediate_msaa_texture = path_intermediate_msaa_texture;
        self.path_intermediate_msaa_view = path_intermediate_msaa_view;
        self.path_intermediate_srv = path_intermediate_srv;
        self.viewport = viewport;
        Ok(())
    }
}

impl DirectXRenderPipelines {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let shadow_pipeline = PipelineState::new(
            device,
            "shadow_pipeline",
            ShaderModule::Shadow,
            4,
            create_blend_state(device)?,
        )?;
        let quad_pipeline = PipelineState::new(
            device,
            "quad_pipeline",
            ShaderModule::Quad,
            64,
            create_blend_state(device)?,
        )?;
        let path_rasterization_pipeline = PipelineState::new(
            device,
            "path_rasterization_pipeline",
            ShaderModule::PathRasterization,
            32,
            create_blend_state_for_path_rasterization(device)?,
        )?;
        let path_sprite_pipeline = PipelineState::new(
            device,
            "path_sprite_pipeline",
            ShaderModule::PathSprite,
            4,
            create_blend_state_for_path_sprite(device)?,
        )?;
        let underline_pipeline = PipelineState::new(
            device,
            "underline_pipeline",
            ShaderModule::Underline,
            4,
            create_blend_state(device)?,
        )?;
        let mono_sprites = PipelineState::new(
            device,
            "monochrome_sprite_pipeline",
            ShaderModule::MonochromeSprite,
            512,
            create_blend_state(device)?,
        )?;
        let poly_sprites = PipelineState::new(
            device,
            "polychrome_sprite_pipeline",
            ShaderModule::PolychromeSprite,
            16,
            create_blend_state(device)?,
        )?;
        let surfaces = PipelineState::new(
            device,
            "surface_pipeline",
            ShaderModule::Surface,
            4,
            create_blend_state(device)?,
        )?;
        let group_sprites = PipelineState::new(
            device,
            "group_sprite_pipeline",
            ShaderModule::GroupSprite,
            1,
            create_blend_state(device)?,
        )?;
        let replace_blend = create_replace_blend_state(device)?;
        let group_blend_sprites = PipelineState::new(
            device,
            "group_blend_sprite_pipeline",
            ShaderModule::GroupSprite,
            1,
            replace_blend.clone(),
        )?;
        let backdrop_downsample = PipelineState::new(
            device,
            "backdrop_downsample_pipeline",
            ShaderModule::BackdropDownsample,
            1,
            replace_blend.clone(),
        )?;
        let backdrop_blur = PipelineState::new(
            device,
            "backdrop_blur_pipeline",
            ShaderModule::BackdropBlur,
            1,
            replace_blend,
        )?;
        let backdrop_composite = PipelineState::new(
            device,
            "backdrop_composite_pipeline",
            ShaderModule::BackdropComposite,
            1,
            create_blend_state(device)?,
        )?;

        Ok(Self {
            shadow_pipeline,
            quad_pipeline,
            path_rasterization_pipeline,
            path_sprite_pipeline,
            underline_pipeline,
            mono_sprites,
            poly_sprites,
            surfaces,
            group_sprites,
            group_blend_sprites,
            backdrop_downsample,
            backdrop_blur,
            backdrop_composite,
        })
    }
}

impl DirectComposition {
    pub fn new(dxgi_device: &IDXGIDevice, hwnd: HWND) -> Result<Self> {
        let comp_device = get_comp_device(dxgi_device)?;
        let comp_target = unsafe { comp_device.CreateTargetForHwnd(hwnd, true) }?;
        let comp_visual = unsafe { comp_device.CreateVisual() }?;

        Ok(Self {
            comp_device,
            comp_target,
            comp_visual,
        })
    }

    pub fn set_swap_chain(&self, swap_chain: &IDXGISwapChain1) -> Result<()> {
        unsafe {
            self.comp_visual.SetContent(swap_chain)?;
            self.comp_target.SetRoot(&self.comp_visual)?;
            self.comp_device.Commit()?;
        }
        Ok(())
    }
}

impl DirectXGlobalElements {
    pub fn new(device: &ID3D11Device) -> Result<Self> {
        let global_params_buffer = unsafe {
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<GlobalParams>() as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut buffer = None;
            device.CreateBuffer(&desc, None, Some(&mut buffer))?;
            [buffer]
        };

        let sampler = unsafe {
            let desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_WRAP,
                AddressV: D3D11_TEXTURE_ADDRESS_WRAP,
                AddressW: D3D11_TEXTURE_ADDRESS_WRAP,
                MipLODBias: 0.0,
                MaxAnisotropy: 1,
                ComparisonFunc: D3D11_COMPARISON_ALWAYS,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: D3D11_FLOAT32_MAX,
            };
            let mut output = None;
            device.CreateSamplerState(&desc, Some(&mut output))?;
            [output]
        };

        Ok(Self {
            global_params_buffer,
            sampler,
        })
    }
}

#[derive(Debug, Default)]
#[repr(C)]
struct GlobalParams {
    gamma_ratios: [f32; 4],
    viewport_size: [f32; 2],
    grayscale_enhanced_contrast: f32,
    _pad: u32,
}

struct PipelineState<T> {
    label: &'static str,
    vertex: ID3D11VertexShader,
    fragment: ID3D11PixelShader,
    buffer: ID3D11Buffer,
    buffer_size: usize,
    view: [Option<ID3D11ShaderResourceView>; 1],
    blend_state: ID3D11BlendState,
    _marker: std::marker::PhantomData<T>,
}

impl<T> PipelineState<T> {
    fn new(
        device: &ID3D11Device,
        label: &'static str,
        shader_module: ShaderModule,
        buffer_size: usize,
        blend_state: ID3D11BlendState,
    ) -> Result<Self> {
        let vertex = {
            let raw_shader = RawShaderBytes::new(shader_module, ShaderTarget::Vertex)?;
            create_vertex_shader(device, raw_shader.as_bytes())?
        };
        let fragment = {
            let raw_shader = RawShaderBytes::new(shader_module, ShaderTarget::Fragment)?;
            create_fragment_shader(device, raw_shader.as_bytes())?
        };
        let buffer = create_buffer(device, std::mem::size_of::<T>(), buffer_size)?;
        let view = create_buffer_view(device, &buffer)?;

        Ok(PipelineState {
            label,
            vertex,
            fragment,
            buffer,
            buffer_size,
            view,
            blend_state,
            _marker: std::marker::PhantomData,
        })
    }

    fn update_buffer(
        &mut self,
        device: &ID3D11Device,
        device_context: &ID3D11DeviceContext,
        data: &[T],
    ) -> Result<()> {
        if self.buffer_size < data.len() {
            let new_buffer_size = data.len().next_power_of_two();
            log::info!(
                "Updating {} buffer size from {} to {}",
                self.label,
                self.buffer_size,
                new_buffer_size
            );
            let buffer = create_buffer(device, std::mem::size_of::<T>(), new_buffer_size)?;
            let view = create_buffer_view(device, &buffer)?;
            self.buffer = buffer;
            self.view = view;
            self.buffer_size = new_buffer_size;
        }
        update_buffer(device_context, &self.buffer, data)
    }

    fn draw(
        &self,
        device_context: &ID3D11DeviceContext,
        viewport: &[D3D11_VIEWPORT],
        global_params: &[Option<ID3D11Buffer>],
        topology: D3D_PRIMITIVE_TOPOLOGY,
        vertex_count: u32,
        instance_count: u32,
    ) -> Result<()> {
        set_pipeline_state(
            device_context,
            &self.view,
            topology,
            viewport,
            &self.vertex,
            &self.fragment,
            global_params,
            &self.blend_state,
        );
        unsafe {
            device_context.DrawInstanced(vertex_count, instance_count, 0, 0);
        }
        Ok(())
    }

    fn draw_with_texture(
        &self,
        device_context: &ID3D11DeviceContext,
        texture: &[Option<ID3D11ShaderResourceView>],
        viewport: &[D3D11_VIEWPORT],
        global_params: &[Option<ID3D11Buffer>],
        sampler: &[Option<ID3D11SamplerState>],
        instance_count: u32,
    ) -> Result<()> {
        self.draw_with_extra_texture(
            device_context,
            texture,
            None,
            viewport,
            global_params,
            sampler,
            instance_count,
        )
    }

    // gpuijs patch: bind texture slots only to the pixel shader. Video surfaces keep
    // the structured instance buffer in the vertex shader's slot 1.
    fn draw_with_pixel_textures(
        &self,
        device_context: &ID3D11DeviceContext,
        textures: &[Option<ID3D11ShaderResourceView>],
        viewport: &[D3D11_VIEWPORT],
        global_params: &[Option<ID3D11Buffer>],
        sampler: &[Option<ID3D11SamplerState>],
        instance_count: u32,
    ) -> Result<()> {
        set_pipeline_state(
            device_context,
            &self.view,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
            viewport,
            &self.vertex,
            &self.fragment,
            global_params,
            &self.blend_state,
        );
        unsafe {
            device_context.PSSetSamplers(0, Some(sampler));
            device_context.PSSetShaderResources(0, Some(textures));
            device_context.DrawInstanced(4, instance_count, 0, 0);
        }
        Ok(())
    }

    fn draw_with_extra_texture(
        &self,
        device_context: &ID3D11DeviceContext,
        texture: &[Option<ID3D11ShaderResourceView>],
        extra_texture: Option<&[Option<ID3D11ShaderResourceView>]>,
        viewport: &[D3D11_VIEWPORT],
        global_params: &[Option<ID3D11Buffer>],
        sampler: &[Option<ID3D11SamplerState>],
        instance_count: u32,
    ) -> Result<()> {
        set_pipeline_state(
            device_context,
            &self.view,
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
            viewport,
            &self.vertex,
            &self.fragment,
            global_params,
            &self.blend_state,
        );
        unsafe {
            device_context.PSSetSamplers(0, Some(sampler));
            device_context.VSSetShaderResources(0, Some(texture));
            device_context.PSSetShaderResources(0, Some(texture));
            if let Some(extra_texture) = extra_texture {
                device_context.PSSetShaderResources(2, Some(extra_texture));
            }

            device_context.DrawInstanced(4, instance_count, 0, 0);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
struct PathRasterizationSprite {
    xy_position: Point<ScaledPixels>,
    st_position: Point<f32>,
    color: Background,
    bounds: Bounds<ScaledPixels>,
}

#[derive(Clone, Copy)]
#[repr(C)]
struct PathSprite {
    bounds: Bounds<ScaledPixels>,
}

// gpuijs patch: one CPU-decoded video surface, matching `SurfaceParams` in shaders.hlsl.
#[derive(Clone, Copy)]
#[repr(C)]
struct SurfaceParams {
    bounds: Bounds<ScaledPixels>,
    content_mask: Bounds<ScaledPixels>,
}

// gpuijs patch: one composited scene group, matching `GroupSprite` in shaders.hlsl.
#[derive(Clone, Copy)]
#[repr(C)]
struct GroupSprite {
    transformation: TransformationMatrix,
    opacity: f32,
    pad0: f32,
    rows: [[f32; 4]; 4],
    offset: [f32; 4],
    mask_origin_size: [f32; 4],
    mask_radii: [f32; 4],
    clip_kind: [f32; 4],
    clip_center: [f32; 4],
    clip_radii: [f32; 4],
    polygon: [[f32; 4]; 32],
    mask_bounds: [f32; 4],
    mask_dir: [f32; 4],
    mask_stops: [[f32; 4]; 8],
    mask_positions: [[f32; 4]; 8],
    viewport_size: [f32; 4],
}

// gpuijs patch: one downsample/blur/composite pass, matching `BackdropPass` in shaders.hlsl.
#[derive(Clone, Copy, Default)]
#[repr(C)]
struct BackdropPass {
    dst: [f32; 4],
    target_size: [f32; 4],
    src: [f32; 4],
    src_texture_size: [f32; 4],
    scale: [f32; 4],
    direction: [f32; 4],
    bounds: [f32; 4],
    radii: [f32; 4],
    mask: [f32; 4],
    mask_radii: [f32; 4],
    shadow_color: [f32; 4],
    sigma_opacity: [f32; 4],
}

fn backdrop_pass(
    dst: [f32; 4],
    target_size: [f32; 2],
    src: [f32; 4],
    src_texture_size: [f32; 2],
    scale: f32,
) -> BackdropPass {
    BackdropPass {
        dst,
        target_size: [target_size[0], target_size[1], 0., 0.],
        src,
        src_texture_size: [src_texture_size[0], src_texture_size[1], 0., 0.],
        scale: [scale, scale, 0., 0.],
        ..BackdropPass::default()
    }
}

fn backdrop_levels(sigma: f32) -> usize {
    (sigma / 3.).log2().floor().clamp(1., 6.) as usize
}

fn backdrop_sigma(sigma: f32, levels: usize) -> f32 {
    let n = (1usize << levels) as f32;
    ((sigma * sigma - (n * n - 1.) / 12.).max(0.) / (n * n))
        .sqrt()
        .max(0.5)
}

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
    let (mask_bounds, mask_dir, mask_stops, mask_positions) = match &effect.mask {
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

impl Drop for DirectXRenderer {
    fn drop(&mut self) {
        #[cfg(debug_assertions)]
        report_live_objects(&self.devices.device).ok();
        unsafe {
            ManuallyDrop::drop(&mut self.devices);
            ManuallyDrop::drop(&mut self.resources);
        }
    }
}

impl Drop for DirectXResources {
    fn drop(&mut self) {
        unsafe {
            ManuallyDrop::drop(&mut self.render_target);
        }
    }
}

#[inline]
fn get_comp_device(dxgi_device: &IDXGIDevice) -> Result<IDCompositionDevice> {
    Ok(unsafe { DCompositionCreateDevice(dxgi_device)? })
}

fn create_swap_chain_for_composition(
    dxgi_factory: &IDXGIFactory6,
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<IDXGISwapChain1> {
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: width,
        Height: height,
        Format: RENDER_TARGET_FORMAT,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: BUFFER_COUNT as u32,
        // Composition SwapChains only support the DXGI_SCALING_STRETCH Scaling.
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        Flags: 0,
    };
    Ok(unsafe { dxgi_factory.CreateSwapChainForComposition(device, &desc, None)? })
}

fn create_swap_chain(
    dxgi_factory: &IDXGIFactory6,
    device: &ID3D11Device,
    hwnd: HWND,
    width: u32,
    height: u32,
) -> Result<IDXGISwapChain1> {
    use windows::Win32::Graphics::Dxgi::DXGI_MWA_NO_ALT_ENTER;

    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: width,
        Height: height,
        Format: RENDER_TARGET_FORMAT,
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: BUFFER_COUNT as u32,
        Scaling: DXGI_SCALING_NONE,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_IGNORE,
        Flags: 0,
    };
    let swap_chain =
        unsafe { dxgi_factory.CreateSwapChainForHwnd(device, hwnd, &desc, None, None) }?;
    unsafe { dxgi_factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER) }?;
    Ok(swap_chain)
}

#[inline]
fn create_resources(
    devices: &DirectXRendererDevices,
    swap_chain: &IDXGISwapChain1,
    width: u32,
    height: u32,
) -> Result<(
    ManuallyDrop<ID3D11Texture2D>,
    [Option<ID3D11RenderTargetView>; 1],
    ID3D11Texture2D,
    [Option<ID3D11ShaderResourceView>; 1],
    ID3D11Texture2D,
    [Option<ID3D11RenderTargetView>; 1],
    [D3D11_VIEWPORT; 1],
)> {
    let (render_target, render_target_view) =
        create_render_target_and_its_view(swap_chain, &devices.device)?;
    let (path_intermediate_texture, path_intermediate_srv) =
        create_path_intermediate_texture(&devices.device, width, height)?;
    let (path_intermediate_msaa_texture, path_intermediate_msaa_view) =
        create_path_intermediate_msaa_texture_and_view(&devices.device, width, height)?;
    let viewport = set_viewport(&devices.device_context, width as f32, height as f32);
    Ok((
        render_target,
        render_target_view,
        path_intermediate_texture,
        path_intermediate_srv,
        path_intermediate_msaa_texture,
        path_intermediate_msaa_view,
        viewport,
    ))
}

#[inline]
fn create_render_target_and_its_view(
    swap_chain: &IDXGISwapChain1,
    device: &ID3D11Device,
) -> Result<(
    ManuallyDrop<ID3D11Texture2D>,
    [Option<ID3D11RenderTargetView>; 1],
)> {
    let render_target: ID3D11Texture2D = unsafe { swap_chain.GetBuffer(0) }?;
    let mut render_target_view = None;
    unsafe { device.CreateRenderTargetView(&render_target, None, Some(&mut render_target_view))? };
    Ok((
        ManuallyDrop::new(render_target),
        [Some(render_target_view.unwrap())],
    ))
}

// gpuijs patch: one renderable, sampleable offscreen target.
fn create_texture_target(device: &ID3D11Device, width: u32, height: u32) -> Result<GroupTexture> {
    let texture = unsafe {
        let mut output = None;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width.max(1),
            Height: height.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: RENDER_TARGET_FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        device.CreateTexture2D(&desc, None, Some(&mut output))?;
        output.unwrap()
    };
    let mut render_target_view = None;
    unsafe { device.CreateRenderTargetView(&texture, None, Some(&mut render_target_view))? };
    let mut shader_resource_view = None;
    unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut shader_resource_view))? };
    Ok(GroupTexture {
        texture,
        render_target_view: [Some(render_target_view.unwrap())],
        shader_resource_view: [Some(shader_resource_view.unwrap())],
    })
}

// gpuijs patch: same-size offscreen targets, one per composited group nesting level.
fn create_group_textures(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<Vec<GroupTexture>> {
    (0..MAX_GROUP_DEPTH)
        .map(|_| create_texture_target(device, width, height))
        .collect()
}

// gpuijs patch: two half-size ping-pong blur targets and one full-size target copy.
fn create_effect_textures(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<(Vec<GroupTexture>, GroupTexture)> {
    let half_width = width.div_ceil(2).max(1);
    let half_height = height.div_ceil(2).max(1);
    let backdrop = (0..2)
        .map(|_| create_texture_target(device, half_width, half_height))
        .collect::<Result<Vec<_>>>()?;
    let copy = create_texture_target(device, width, height)?;
    Ok((backdrop, copy))
}

// gpuijs patch: one sampleable NV12 plane texture.
fn create_video_plane_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
) -> Result<(ID3D11Texture2D, [Option<ID3D11ShaderResourceView>; 1])> {
    let texture = unsafe {
        let mut output = None;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width.max(1),
            Height: height.max(1),
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        device.CreateTexture2D(&desc, None, Some(&mut output))?;
        output.unwrap()
    };
    let mut shader_resource_view = None;
    unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut shader_resource_view))? };
    Ok((texture, [Some(shader_resource_view.unwrap())]))
}

// gpuijs patch: allocate the full-resolution Y plane and half-resolution interleaved
// Cb/Cr plane used by CPU-decoded video surfaces.
fn create_video_surface_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<DirectXVideoSurfaceTexture> {
    let (y_texture, y_view) =
        create_video_plane_texture(device, width, height, DXGI_FORMAT_R8_UNORM)?;
    let (uv_texture, uv_view) = create_video_plane_texture(
        device,
        width.div_ceil(2),
        height.div_ceil(2),
        DXGI_FORMAT_R8G8_UNORM,
    )?;
    Ok(DirectXVideoSurfaceTexture {
        width,
        height,
        current_frame: None,
        y_texture,
        y_view,
        uv_texture,
        uv_view,
    })
}

#[inline]
fn create_path_intermediate_texture(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<(ID3D11Texture2D, [Option<ID3D11ShaderResourceView>; 1])> {
    let texture = unsafe {
        let mut output = None;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: RENDER_TARGET_FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        device.CreateTexture2D(&desc, None, Some(&mut output))?;
        output.unwrap()
    };

    let mut shader_resource_view = None;
    unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut shader_resource_view))? };

    Ok((texture, [Some(shader_resource_view.unwrap())]))
}

#[inline]
fn create_path_intermediate_msaa_texture_and_view(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<(ID3D11Texture2D, [Option<ID3D11RenderTargetView>; 1])> {
    let msaa_texture = unsafe {
        let mut output = None;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: RENDER_TARGET_FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: PATH_MULTISAMPLE_COUNT,
                Quality: D3D11_STANDARD_MULTISAMPLE_PATTERN.0 as u32,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        device.CreateTexture2D(&desc, None, Some(&mut output))?;
        output.unwrap()
    };
    let mut msaa_view = None;
    unsafe { device.CreateRenderTargetView(&msaa_texture, None, Some(&mut msaa_view))? };
    Ok((msaa_texture, [Some(msaa_view.unwrap())]))
}

#[inline]
fn set_viewport(
    device_context: &ID3D11DeviceContext,
    width: f32,
    height: f32,
) -> [D3D11_VIEWPORT; 1] {
    let viewport = [D3D11_VIEWPORT {
        TopLeftX: 0.0,
        TopLeftY: 0.0,
        Width: width,
        Height: height,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    }];
    unsafe { device_context.RSSetViewports(Some(&viewport)) };
    viewport
}

#[inline]
fn set_rasterizer_state(device: &ID3D11Device, device_context: &ID3D11DeviceContext) -> Result<()> {
    let desc = D3D11_RASTERIZER_DESC {
        FillMode: D3D11_FILL_SOLID,
        CullMode: D3D11_CULL_NONE,
        FrontCounterClockwise: false.into(),
        DepthBias: 0,
        DepthBiasClamp: 0.0,
        SlopeScaledDepthBias: 0.0,
        DepthClipEnable: true.into(),
        ScissorEnable: false.into(),
        MultisampleEnable: true.into(),
        AntialiasedLineEnable: false.into(),
    };
    let rasterizer_state = unsafe {
        let mut state = None;
        device.CreateRasterizerState(&desc, Some(&mut state))?;
        state.unwrap()
    };
    unsafe { device_context.RSSetState(&rasterizer_state) };
    Ok(())
}

// https://learn.microsoft.com/en-us/windows/win32/api/d3d11/ns-d3d11-d3d11_blend_desc
#[inline]
fn create_blend_state(device: &ID3D11Device) -> Result<ID3D11BlendState> {
    // If the feature level is set to greater than D3D_FEATURE_LEVEL_9_3, the display
    // device performs the blend in linear space, which is ideal.
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0].BlendEnable = true.into();
    desc.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].SrcBlend = D3D11_BLEND_SRC_ALPHA;
    desc.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
    desc.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
    // gpuijs patch: alpha composites "over" (was additive), so a group's offscreen alpha
    // is its coverage; an opaque window stays opaque either way.
    desc.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
    desc.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
    unsafe {
        let mut state = None;
        device.CreateBlendState(&desc, Some(&mut state))?;
        Ok(state.unwrap())
    }
}

#[inline]
fn create_replace_blend_state(device: &ID3D11Device) -> Result<ID3D11BlendState> {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0].BlendEnable = false.into();
    desc.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
    unsafe {
        let mut state = None;
        device.CreateBlendState(&desc, Some(&mut state))?;
        Ok(state.unwrap())
    }
}

#[inline]
fn create_blend_state_for_path_rasterization(device: &ID3D11Device) -> Result<ID3D11BlendState> {
    // If the feature level is set to greater than D3D_FEATURE_LEVEL_9_3, the display
    // device performs the blend in linear space, which is ideal.
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0].BlendEnable = true.into();
    desc.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].SrcBlend = D3D11_BLEND_ONE;
    desc.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
    desc.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
    desc.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_INV_SRC_ALPHA;
    desc.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
    unsafe {
        let mut state = None;
        device.CreateBlendState(&desc, Some(&mut state))?;
        Ok(state.unwrap())
    }
}

#[inline]
fn create_blend_state_for_path_sprite(device: &ID3D11Device) -> Result<ID3D11BlendState> {
    // If the feature level is set to greater than D3D_FEATURE_LEVEL_9_3, the display
    // device performs the blend in linear space, which is ideal.
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0].BlendEnable = true.into();
    desc.RenderTarget[0].BlendOp = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].BlendOpAlpha = D3D11_BLEND_OP_ADD;
    desc.RenderTarget[0].SrcBlend = D3D11_BLEND_ONE;
    desc.RenderTarget[0].SrcBlendAlpha = D3D11_BLEND_ONE;
    desc.RenderTarget[0].DestBlend = D3D11_BLEND_INV_SRC_ALPHA;
    desc.RenderTarget[0].DestBlendAlpha = D3D11_BLEND_ONE;
    desc.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
    unsafe {
        let mut state = None;
        device.CreateBlendState(&desc, Some(&mut state))?;
        Ok(state.unwrap())
    }
}

#[inline]
fn create_vertex_shader(device: &ID3D11Device, bytes: &[u8]) -> Result<ID3D11VertexShader> {
    unsafe {
        let mut shader = None;
        device.CreateVertexShader(bytes, None, Some(&mut shader))?;
        Ok(shader.unwrap())
    }
}

#[inline]
fn create_fragment_shader(device: &ID3D11Device, bytes: &[u8]) -> Result<ID3D11PixelShader> {
    unsafe {
        let mut shader = None;
        device.CreatePixelShader(bytes, None, Some(&mut shader))?;
        Ok(shader.unwrap())
    }
}

#[inline]
fn create_buffer(
    device: &ID3D11Device,
    element_size: usize,
    buffer_size: usize,
) -> Result<ID3D11Buffer> {
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: (element_size * buffer_size) as u32,
        Usage: D3D11_USAGE_DYNAMIC,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
        MiscFlags: D3D11_RESOURCE_MISC_BUFFER_STRUCTURED.0 as u32,
        StructureByteStride: element_size as u32,
    };
    let mut buffer = None;
    unsafe { device.CreateBuffer(&desc, None, Some(&mut buffer)) }?;
    Ok(buffer.unwrap())
}

#[inline]
fn create_buffer_view(
    device: &ID3D11Device,
    buffer: &ID3D11Buffer,
) -> Result<[Option<ID3D11ShaderResourceView>; 1]> {
    let mut view = None;
    unsafe { device.CreateShaderResourceView(buffer, None, Some(&mut view)) }?;
    Ok([view])
}

#[inline]
fn update_buffer<T>(
    device_context: &ID3D11DeviceContext,
    buffer: &ID3D11Buffer,
    data: &[T],
) -> Result<()> {
    unsafe {
        let mut dest = std::mem::zeroed();
        device_context.Map(buffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut dest))?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), dest.pData as _, data.len());
        device_context.Unmap(buffer, 0);
    }
    Ok(())
}

#[inline]
fn set_pipeline_state(
    device_context: &ID3D11DeviceContext,
    buffer_view: &[Option<ID3D11ShaderResourceView>],
    topology: D3D_PRIMITIVE_TOPOLOGY,
    viewport: &[D3D11_VIEWPORT],
    vertex_shader: &ID3D11VertexShader,
    fragment_shader: &ID3D11PixelShader,
    global_params: &[Option<ID3D11Buffer>],
    blend_state: &ID3D11BlendState,
) {
    unsafe {
        device_context.VSSetShaderResources(1, Some(buffer_view));
        device_context.PSSetShaderResources(1, Some(buffer_view));
        device_context.IASetPrimitiveTopology(topology);
        device_context.RSSetViewports(Some(viewport));
        device_context.VSSetShader(vertex_shader, None);
        device_context.PSSetShader(fragment_shader, None);
        device_context.VSSetConstantBuffers(0, Some(global_params));
        device_context.PSSetConstantBuffers(0, Some(global_params));
        device_context.OMSetBlendState(blend_state, None, 0xFFFFFFFF);
    }
}

#[cfg(debug_assertions)]
fn report_live_objects(device: &ID3D11Device) -> Result<()> {
    let debug_device: ID3D11Debug = device.cast()?;
    unsafe {
        debug_device.ReportLiveDeviceObjects(D3D11_RLDO_DETAIL)?;
    }
    Ok(())
}

const BUFFER_COUNT: usize = 3;

pub(crate) mod shader_resources {
    use anyhow::Result;

    #[cfg(debug_assertions)]
    use windows::{
        Win32::Graphics::Direct3D::{
            Fxc::{D3DCOMPILE_DEBUG, D3DCOMPILE_SKIP_OPTIMIZATION, D3DCompile},
            ID3DBlob,
        },
        core::PCSTR,
    };

    #[derive(Copy, Clone, Debug, Eq, PartialEq)]
    pub(crate) enum ShaderModule {
        Quad,
        Shadow,
        Underline,
        PathRasterization,
        PathSprite,
        MonochromeSprite,
        PolychromeSprite,
        Surface,
        GroupSprite,
        BackdropDownsample,
        BackdropBlur,
        BackdropComposite,
        EmojiRasterization,
    }

    #[derive(Copy, Clone, Debug, Eq, PartialEq)]
    pub(crate) enum ShaderTarget {
        Vertex,
        Fragment,
    }

    pub(crate) struct RawShaderBytes<'t> {
        inner: &'t [u8],

        #[cfg(debug_assertions)]
        _blob: ID3DBlob,
    }

    impl<'t> RawShaderBytes<'t> {
        pub(crate) fn new(module: ShaderModule, target: ShaderTarget) -> Result<Self> {
            #[cfg(not(debug_assertions))]
            {
                Ok(Self::from_bytes(module, target))
            }
            #[cfg(debug_assertions)]
            {
                let blob = build_shader_blob(module, target)?;
                let inner = unsafe {
                    std::slice::from_raw_parts(
                        blob.GetBufferPointer() as *const u8,
                        blob.GetBufferSize(),
                    )
                };
                Ok(Self { inner, _blob: blob })
            }
        }

        pub(crate) fn as_bytes(&'t self) -> &'t [u8] {
            self.inner
        }

        #[cfg(not(debug_assertions))]
        fn from_bytes(module: ShaderModule, target: ShaderTarget) -> Self {
            let bytes = match module {
                ShaderModule::Quad => match target {
                    ShaderTarget::Vertex => QUAD_VERTEX_BYTES,
                    ShaderTarget::Fragment => QUAD_FRAGMENT_BYTES,
                },
                ShaderModule::Shadow => match target {
                    ShaderTarget::Vertex => SHADOW_VERTEX_BYTES,
                    ShaderTarget::Fragment => SHADOW_FRAGMENT_BYTES,
                },
                ShaderModule::Underline => match target {
                    ShaderTarget::Vertex => UNDERLINE_VERTEX_BYTES,
                    ShaderTarget::Fragment => UNDERLINE_FRAGMENT_BYTES,
                },
                ShaderModule::PathRasterization => match target {
                    ShaderTarget::Vertex => PATH_RASTERIZATION_VERTEX_BYTES,
                    ShaderTarget::Fragment => PATH_RASTERIZATION_FRAGMENT_BYTES,
                },
                ShaderModule::PathSprite => match target {
                    ShaderTarget::Vertex => PATH_SPRITE_VERTEX_BYTES,
                    ShaderTarget::Fragment => PATH_SPRITE_FRAGMENT_BYTES,
                },
                ShaderModule::MonochromeSprite => match target {
                    ShaderTarget::Vertex => MONOCHROME_SPRITE_VERTEX_BYTES,
                    ShaderTarget::Fragment => MONOCHROME_SPRITE_FRAGMENT_BYTES,
                },
                ShaderModule::PolychromeSprite => match target {
                    ShaderTarget::Vertex => POLYCHROME_SPRITE_VERTEX_BYTES,
                    ShaderTarget::Fragment => POLYCHROME_SPRITE_FRAGMENT_BYTES,
                },
                ShaderModule::Surface => match target {
                    ShaderTarget::Vertex => SURFACE_VERTEX_BYTES,
                    ShaderTarget::Fragment => SURFACE_FRAGMENT_BYTES,
                },
                ShaderModule::GroupSprite => match target {
                    ShaderTarget::Vertex => GROUP_SPRITE_VERTEX_BYTES,
                    ShaderTarget::Fragment => GROUP_SPRITE_FRAGMENT_BYTES,
                },
                ShaderModule::BackdropDownsample => match target {
                    ShaderTarget::Vertex => BACKDROP_DOWNSAMPLE_VERTEX_BYTES,
                    ShaderTarget::Fragment => BACKDROP_DOWNSAMPLE_FRAGMENT_BYTES,
                },
                ShaderModule::BackdropBlur => match target {
                    ShaderTarget::Vertex => BACKDROP_BLUR_VERTEX_BYTES,
                    ShaderTarget::Fragment => BACKDROP_BLUR_FRAGMENT_BYTES,
                },
                ShaderModule::BackdropComposite => match target {
                    ShaderTarget::Vertex => BACKDROP_COMPOSITE_VERTEX_BYTES,
                    ShaderTarget::Fragment => BACKDROP_COMPOSITE_FRAGMENT_BYTES,
                },
                ShaderModule::EmojiRasterization => match target {
                    ShaderTarget::Vertex => EMOJI_RASTERIZATION_VERTEX_BYTES,
                    ShaderTarget::Fragment => EMOJI_RASTERIZATION_FRAGMENT_BYTES,
                },
            };
            Self { inner: bytes }
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn build_shader_blob(entry: ShaderModule, target: ShaderTarget) -> Result<ID3DBlob> {
        unsafe {
            // A debug executable may run on a different machine from its build tree.
            let shader = if matches!(entry, ShaderModule::EmojiRasterization) {
                include_str!("color_text_raster.hlsl")
            } else {
                include_str!("shaders.hlsl")
            }
            .replace(
                r#"#include "alpha_correction.hlsl""#,
                include_str!("alpha_correction.hlsl"),
            );

            let entry = format!(
                "{}_{}\0",
                entry.as_str(),
                match target {
                    ShaderTarget::Vertex => "vertex",
                    ShaderTarget::Fragment => "fragment",
                }
            );
            let target = match target {
                ShaderTarget::Vertex => "vs_4_1\0",
                ShaderTarget::Fragment => "ps_4_1\0",
            };

            let mut compile_blob = None;
            let mut error_blob = None;
            let entry_point = PCSTR::from_raw(entry.as_ptr());
            let target_cstr = PCSTR::from_raw(target.as_ptr());
            let ret = D3DCompile(
                shader.as_ptr().cast(),
                shader.len(),
                PCSTR::null(),
                None,
                None,
                entry_point,
                target_cstr,
                D3DCOMPILE_DEBUG | D3DCOMPILE_SKIP_OPTIMIZATION,
                0,
                &mut compile_blob,
                Some(&mut error_blob),
            );
            if ret.is_err() {
                let Some(error_blob) = error_blob else {
                    return Err(anyhow::anyhow!("{ret:?}"));
                };

                let error_string =
                    std::ffi::CStr::from_ptr(error_blob.GetBufferPointer() as *const i8)
                        .to_string_lossy();
                log::error!("Shader compile error: {}", error_string);
                return Err(anyhow::anyhow!("Compile error: {}", error_string));
            }
            Ok(compile_blob.unwrap())
        }
    }

    #[cfg(not(debug_assertions))]
    include!(concat!(env!("OUT_DIR"), "/shaders_bytes.rs"));

    #[cfg(debug_assertions)]
    impl ShaderModule {
        pub fn as_str(&self) -> &str {
            match self {
                ShaderModule::Quad => "quad",
                ShaderModule::Shadow => "shadow",
                ShaderModule::Underline => "underline",
                ShaderModule::PathRasterization => "path_rasterization",
                ShaderModule::PathSprite => "path_sprite",
                ShaderModule::MonochromeSprite => "monochrome_sprite",
                ShaderModule::PolychromeSprite => "polychrome_sprite",
                ShaderModule::Surface => "surface",
                ShaderModule::GroupSprite => "group_sprite",
                ShaderModule::BackdropDownsample => "backdrop_downsample",
                ShaderModule::BackdropBlur => "backdrop_blur",
                ShaderModule::BackdropComposite => "backdrop_composite",
                ShaderModule::EmojiRasterization => "emoji_rasterization",
            }
        }
    }
}

mod nvidia {
    use std::{
        ffi::CStr,
        os::raw::{c_char, c_int, c_uint},
    };

    use anyhow::Result;
    use windows::{Win32::System::LibraryLoader::GetProcAddress, core::s};

    use crate::with_dll_library;

    // https://github.com/NVIDIA/nvapi/blob/7cb76fce2f52de818b3da497af646af1ec16ce27/nvapi_lite_common.h#L180
    const NVAPI_SHORT_STRING_MAX: usize = 64;

    // https://github.com/NVIDIA/nvapi/blob/7cb76fce2f52de818b3da497af646af1ec16ce27/nvapi_lite_common.h#L235
    #[allow(non_camel_case_types)]
    type NvAPI_ShortString = [c_char; NVAPI_SHORT_STRING_MAX];

    // https://github.com/NVIDIA/nvapi/blob/7cb76fce2f52de818b3da497af646af1ec16ce27/nvapi_lite_common.h#L447
    #[allow(non_camel_case_types)]
    type NvAPI_SYS_GetDriverAndBranchVersion_t = unsafe extern "C" fn(
        driver_version: *mut c_uint,
        build_branch_string: *mut NvAPI_ShortString,
    ) -> c_int;

    pub(super) fn get_driver_version() -> Result<String> {
        #[cfg(target_pointer_width = "64")]
        let nvidia_dll_name = s!("nvapi64.dll");
        #[cfg(target_pointer_width = "32")]
        let nvidia_dll_name = s!("nvapi.dll");

        with_dll_library(nvidia_dll_name, |nvidia_dll| unsafe {
            let nvapi_query_addr = GetProcAddress(nvidia_dll, s!("nvapi_QueryInterface"))
                .ok_or_else(|| anyhow::anyhow!("Failed to get nvapi_QueryInterface address"))?;
            let nvapi_query: extern "C" fn(u32) -> *mut () = std::mem::transmute(nvapi_query_addr);

            // https://github.com/NVIDIA/nvapi/blob/7cb76fce2f52de818b3da497af646af1ec16ce27/nvapi_interface.h#L41
            let nvapi_get_driver_version_ptr = nvapi_query(0x2926aaad);
            if nvapi_get_driver_version_ptr.is_null() {
                anyhow::bail!("Failed to get NVIDIA driver version function pointer");
            }
            let nvapi_get_driver_version: NvAPI_SYS_GetDriverAndBranchVersion_t =
                std::mem::transmute(nvapi_get_driver_version_ptr);

            let mut driver_version: c_uint = 0;
            let mut build_branch_string: NvAPI_ShortString = [0; NVAPI_SHORT_STRING_MAX];
            let result = nvapi_get_driver_version(
                &mut driver_version as *mut c_uint,
                &mut build_branch_string as *mut NvAPI_ShortString,
            );

            if result != 0 {
                anyhow::bail!(
                    "Failed to get NVIDIA driver version, error code: {}",
                    result
                );
            }
            let major = driver_version / 100;
            let minor = driver_version % 100;
            let branch_string = CStr::from_ptr(build_branch_string.as_ptr());
            Ok(format!(
                "{}.{} {}",
                major,
                minor,
                branch_string.to_string_lossy()
            ))
        })
    }
}

mod amd {
    use std::os::raw::{c_char, c_int, c_void};

    use anyhow::Result;
    use windows::{Win32::System::LibraryLoader::GetProcAddress, core::s};

    use crate::with_dll_library;

    // https://github.com/GPUOpen-LibrariesAndSDKs/AGS_SDK/blob/5d8812d703d0335741b6f7ffc37838eeb8b967f7/ags_lib/inc/amd_ags.h#L145
    const AGS_CURRENT_VERSION: i32 = (6 << 22) | (3 << 12);

    // https://github.com/GPUOpen-LibrariesAndSDKs/AGS_SDK/blob/5d8812d703d0335741b6f7ffc37838eeb8b967f7/ags_lib/inc/amd_ags.h#L204
    // This is an opaque type, using struct to represent it properly for FFI
    #[repr(C)]
    struct AGSContext {
        _private: [u8; 0],
    }

    #[repr(C)]
    pub struct AGSGPUInfo {
        pub driver_version: *const c_char,
        pub radeon_software_version: *const c_char,
        pub num_devices: c_int,
        pub devices: *mut c_void,
    }

    // https://github.com/GPUOpen-LibrariesAndSDKs/AGS_SDK/blob/5d8812d703d0335741b6f7ffc37838eeb8b967f7/ags_lib/inc/amd_ags.h#L429
    #[allow(non_camel_case_types)]
    type agsInitialize_t = unsafe extern "C" fn(
        version: c_int,
        config: *const c_void,
        context: *mut *mut AGSContext,
        gpu_info: *mut AGSGPUInfo,
    ) -> c_int;

    // https://github.com/GPUOpen-LibrariesAndSDKs/AGS_SDK/blob/5d8812d703d0335741b6f7ffc37838eeb8b967f7/ags_lib/inc/amd_ags.h#L436
    #[allow(non_camel_case_types)]
    type agsDeInitialize_t = unsafe extern "C" fn(context: *mut AGSContext) -> c_int;

    pub(super) fn get_driver_version() -> Result<String> {
        #[cfg(target_pointer_width = "64")]
        let amd_dll_name = s!("amd_ags_x64.dll");
        #[cfg(target_pointer_width = "32")]
        let amd_dll_name = s!("amd_ags_x86.dll");

        with_dll_library(amd_dll_name, |amd_dll| unsafe {
            let ags_initialize_addr = GetProcAddress(amd_dll, s!("agsInitialize"))
                .ok_or_else(|| anyhow::anyhow!("Failed to get agsInitialize address"))?;
            let ags_deinitialize_addr = GetProcAddress(amd_dll, s!("agsDeInitialize"))
                .ok_or_else(|| anyhow::anyhow!("Failed to get agsDeInitialize address"))?;

            let ags_initialize: agsInitialize_t = std::mem::transmute(ags_initialize_addr);
            let ags_deinitialize: agsDeInitialize_t = std::mem::transmute(ags_deinitialize_addr);

            let mut context: *mut AGSContext = std::ptr::null_mut();
            let mut gpu_info: AGSGPUInfo = AGSGPUInfo {
                driver_version: std::ptr::null(),
                radeon_software_version: std::ptr::null(),
                num_devices: 0,
                devices: std::ptr::null_mut(),
            };

            let result = ags_initialize(
                AGS_CURRENT_VERSION,
                std::ptr::null(),
                &mut context,
                &mut gpu_info,
            );
            if result != 0 {
                anyhow::bail!("Failed to initialize AMD AGS, error code: {}", result);
            }

            // Vulkan actually returns this as the driver version
            let software_version = if !gpu_info.radeon_software_version.is_null() {
                std::ffi::CStr::from_ptr(gpu_info.radeon_software_version)
                    .to_string_lossy()
                    .into_owned()
            } else {
                "Unknown Radeon Software Version".to_string()
            };

            let driver_version = if !gpu_info.driver_version.is_null() {
                std::ffi::CStr::from_ptr(gpu_info.driver_version)
                    .to_string_lossy()
                    .into_owned()
            } else {
                "Unknown Radeon Driver Version".to_string()
            };

            ags_deinitialize(context);
            Ok(format!("{} ({})", software_version, driver_version))
        })
    }
}

mod dxgi {
    use windows::{
        Win32::Graphics::Dxgi::{IDXGIAdapter1, IDXGIDevice},
        core::Interface,
    };

    pub(super) fn get_driver_version(adapter: &IDXGIAdapter1) -> anyhow::Result<String> {
        let number = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID as _) }?;
        Ok(format!(
            "{}.{}.{}.{}",
            number >> 48,
            (number >> 32) & 0xFFFF,
            (number >> 16) & 0xFFFF,
            number & 0xFFFF
        ))
    }
}
