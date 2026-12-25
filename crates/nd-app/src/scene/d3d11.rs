//! Draws a scene with GPUI's own Direct3D device into a texture that GPUI composites.
//!
//! Nothing is drawn while nothing changed, and the shadow map only follows the things that cast
//! shadows, so a still scene costs one textured rectangle.

use super::{
    governor::Quality,
    mesh::Vertex,
    render::{DrawSpec, FrameData, MeshSlot, ObjectData, Scene, frame_data, object_data},
};
use anyhow::{Context as _, Result};
use bytemuck::Zeroable;
use gpui::{D3d11Painter, DevicePixels, Size};
use std::{
    cell::{Cell, RefCell},
    time::Instant,
};
use windows::{
    Win32::Graphics::{
        Direct3D::{
            D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
            D3D11_SRV_DIMENSION_TEXTURE2D,
        },
        Direct3D11::*,
        Dxgi::Common::*,
    },
    core::{Interface, s},
};

const COLOR: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
/// Results arrive a few frames late; asking earlier would stall the processor.
const TIMERS: usize = 5;

macro_rules! shader {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name, ".cso"))
    };
}

struct GpuMesh {
    version: u32,
    vertices: ID3D11Buffer,
    indices: ID3D11Buffer,
    count: u32,
}

struct Timer {
    disjoint: ID3D11Query,
    start: ID3D11Query,
    end: ID3D11Query,
    pending: bool,
}

struct Shadow {
    size: u32,
    /// Shape and place of everything in the map.
    key: Vec<(u32, [f32; 16])>,
    view: ID3D11DepthStencilView,
    source: ID3D11ShaderResourceView,
}

struct Target {
    size: (u32, u32),
    wanted: u32,
    samples: u32,
    color: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    dsv: ID3D11DepthStencilView,
    resolved: ID3D11Texture2D,
    source: ID3D11ShaderResourceView,
}

struct Gpu {
    device: ID3D11Device,
    meshes: Vec<GpuMesh>,
    frame: ID3D11Buffer,
    object: ID3D11Buffer,
    layout: ID3D11InputLayout,
    vs: ID3D11VertexShader,
    vs_shadow: ID3D11VertexShader,
    vs_ground: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    ps_ground: ID3D11PixelShader,
    raster: ID3D11RasterizerState,
    shadow_raster: ID3D11RasterizerState,
    depth: ID3D11DepthStencilState,
    depth_read: ID3D11DepthStencilState,
    over: ID3D11BlendState,
    samplers: [Option<ID3D11SamplerState>; 2],
    land: ID3D11ShaderResourceView,
    shadow: Option<Shadow>,
    target: Option<Target>,
    timers: Vec<Timer>,
    next_timer: usize,
}

pub struct Painter<S> {
    pub scene: S,
    gpu: RefCell<Option<Gpu>>,
    draws: RefCell<Vec<DrawSpec>>,
    quality: Cell<Quality>,
    dirty: Cell<bool>,
    failed: Cell<bool>,
    /// Milliseconds of the last measured frame.
    cost: Cell<Option<f32>>,
    painted: Cell<u64>,
}

fn made<T>(slot: Option<T>) -> Result<T> {
    slot.context("Direct3D returned nothing")
}

fn buffer(device: &ID3D11Device, bytes: &[u8], bind: D3D11_BIND_FLAG) -> Result<ID3D11Buffer> {
    let mut padded = bytes.to_vec();
    padded.resize(bytes.len().next_multiple_of(16).max(16), 0);
    let desc = D3D11_BUFFER_DESC {
        ByteWidth: padded.len() as u32,
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        ..Default::default()
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: padded.as_ptr().cast(),
        ..Default::default()
    };
    let mut out = None;
    // SAFETY: the initial data is as long as the buffer and outlives the call.
    unsafe { device.CreateBuffer(&desc, Some(&init), Some(&mut out))? };
    made(out)
}

fn texture(
    device: &ID3D11Device,
    size: (u32, u32),
    format: DXGI_FORMAT,
    samples: u32,
    bind: i32,
    pixels: Option<&[u8]>,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.0,
        Height: size.1,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: samples,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind as u32,
        ..Default::default()
    };
    let init = pixels.map(|p| D3D11_SUBRESOURCE_DATA {
        pSysMem: p.as_ptr().cast(),
        SysMemPitch: size.0 * (p.len() as u32 / (size.0 * size.1)),
        SysMemSlicePitch: 0,
    });
    let mut out = None;
    // SAFETY: the pixels cover the whole texture at the pitch given above.
    unsafe { device.CreateTexture2D(&desc, init.as_ref().map(|i| i as *const _), Some(&mut out))? };
    made(out)
}

fn source(device: &ID3D11Device, texture: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
    let mut out = None;
    // SAFETY: plain creation call with a live texture.
    unsafe { device.CreateShaderResourceView(texture, None, Some(&mut out))? };
    made(out)
}

fn supported_samples(device: &ID3D11Device, wanted: u32) -> u32 {
    [4, 2]
        .into_iter()
        .filter(|&n| n <= wanted)
        // SAFETY: queries a capability, no memory is shared.
        .find(|&n| unsafe { device.CheckMultisampleQualityLevels(COLOR, n) }.is_ok_and(|q| q > 0))
        .unwrap_or(1)
}

fn viewport(ctx: &ID3D11DeviceContext, width: u32, height: u32) {
    let area = D3D11_VIEWPORT {
        Width: width as f32,
        Height: height as f32,
        MaxDepth: 1.0,
        ..Default::default()
    };
    // SAFETY: the area is copied during the call.
    unsafe { ctx.RSSetViewports(Some(&[area])) };
}

impl Gpu {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let (mut layout, mut vs, mut vs_shadow, mut vs_ground) = (None, None, None, None);
        let (mut ps, mut ps_ground, mut raster, mut shadow_raster) = (None, None, None, None);
        let (mut depth, mut depth_read, mut over) = (None, None, None);
        let (mut compare, mut wrap) = (None, None);
        let element = |name, format, offset| D3D11_INPUT_ELEMENT_DESC {
            SemanticName: name,
            Format: format,
            AlignedByteOffset: offset,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            ..Default::default()
        };
        let elements = [
            element(s!("POSITION"), DXGI_FORMAT_R32G32B32_FLOAT, 0),
            element(s!("NORMAL"), DXGI_FORMAT_R32G32B32_FLOAT, 12),
            element(s!("TEXCOORD"), DXGI_FORMAT_R32G32_FLOAT, 24),
            element(s!("MATERIAL"), DXGI_FORMAT_R32_UINT, 32),
        ];
        let rasterizer = D3D11_RASTERIZER_DESC {
            FillMode: D3D11_FILL_SOLID,
            CullMode: D3D11_CULL_BACK,
            FrontCounterClockwise: true.into(),
            DepthClipEnable: true.into(),
            MultisampleEnable: true.into(),
            ..Default::default()
        };
        let slanted = D3D11_RASTERIZER_DESC {
            SlopeScaledDepthBias: 1.6,
            ..rasterizer
        };
        let depth_desc = D3D11_DEPTH_STENCIL_DESC {
            DepthEnable: true.into(),
            DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ALL,
            DepthFunc: D3D11_COMPARISON_LESS,
            ..Default::default()
        };
        let read_only = D3D11_DEPTH_STENCIL_DESC {
            DepthWriteMask: D3D11_DEPTH_WRITE_MASK_ZERO,
            ..depth_desc
        };
        let mut blend = D3D11_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let sampler = |filter, address, comparison| D3D11_SAMPLER_DESC {
            Filter: filter,
            AddressU: address,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            ComparisonFunc: comparison,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        let compare_desc = sampler(
            D3D11_FILTER_COMPARISON_MIN_MAG_LINEAR_MIP_POINT,
            D3D11_TEXTURE_ADDRESS_CLAMP,
            D3D11_COMPARISON_LESS_EQUAL,
        );
        let wrap_desc = sampler(
            D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            D3D11_TEXTURE_ADDRESS_WRAP,
            D3D11_COMPARISON_NEVER,
        );
        // SAFETY: creation calls; every descriptor lives until the call returns.
        unsafe {
            device.CreateInputLayout(&elements, shader!("vs"), Some(&mut layout))?;
            device.CreateVertexShader(shader!("vs"), None, Some(&mut vs))?;
            device.CreateVertexShader(shader!("vs_shadow"), None, Some(&mut vs_shadow))?;
            device.CreateVertexShader(shader!("vs_ground"), None, Some(&mut vs_ground))?;
            device.CreatePixelShader(shader!("ps"), None, Some(&mut ps))?;
            device.CreatePixelShader(shader!("ps_ground"), None, Some(&mut ps_ground))?;
            device.CreateRasterizerState(&rasterizer, Some(&mut raster))?;
            device.CreateRasterizerState(&slanted, Some(&mut shadow_raster))?;
            device.CreateDepthStencilState(&depth_desc, Some(&mut depth))?;
            device.CreateDepthStencilState(&read_only, Some(&mut depth_read))?;
            device.CreateBlendState(&blend, Some(&mut over))?;
            device.CreateSamplerState(&compare_desc, Some(&mut compare))?;
            device.CreateSamplerState(&wrap_desc, Some(&mut wrap))?;
        }
        let land = texture(
            device,
            (512, 256),
            DXGI_FORMAT_R8_UNORM,
            1,
            D3D11_BIND_SHADER_RESOURCE.0,
            Some(include_bytes!("../../assets/scene/land.r8")),
        )?;
        let query = |kind| -> Result<ID3D11Query> {
            let mut out = None;
            // SAFETY: plain creation call.
            unsafe {
                device.CreateQuery(
                    &D3D11_QUERY_DESC {
                        Query: kind,
                        MiscFlags: 0,
                    },
                    Some(&mut out),
                )?
            };
            made(out)
        };
        // Timers are a luxury: without them the processor time stands in.
        let timers = (0..TIMERS)
            .map(|_| {
                Ok(Timer {
                    disjoint: query(D3D11_QUERY_TIMESTAMP_DISJOINT)?,
                    start: query(D3D11_QUERY_TIMESTAMP)?,
                    end: query(D3D11_QUERY_TIMESTAMP)?,
                    pending: false,
                })
            })
            .collect::<Result<Vec<_>>>()
            .unwrap_or_default();
        let constants = |bytes: &[u8]| buffer(device, bytes, D3D11_BIND_CONSTANT_BUFFER);
        Ok(Self {
            device: device.clone(),
            meshes: Vec::new(),
            frame: constants(bytemuck::bytes_of(&FrameData::zeroed()))?,
            object: constants(bytemuck::bytes_of(&ObjectData::zeroed()))?,
            layout: made(layout)?,
            vs: made(vs)?,
            vs_shadow: made(vs_shadow)?,
            vs_ground: made(vs_ground)?,
            ps: made(ps)?,
            ps_ground: made(ps_ground)?,
            raster: made(raster)?,
            shadow_raster: made(shadow_raster)?,
            depth: made(depth)?,
            depth_read: made(depth_read)?,
            over: made(over)?,
            samplers: [compare, wrap],
            land: source(device, &land)?,
            shadow: None,
            target: None,
            timers,
            next_timer: 0,
        })
    }

    fn update_meshes(&mut self, slots: &[MeshSlot]) -> Result<()> {
        for (index, slot) in slots.iter().enumerate() {
            if self
                .meshes
                .get(index)
                .is_some_and(|m| m.version == slot.version)
            {
                continue;
            }
            let vertices = bytemuck::cast_slice(&slot.mesh.vertices);
            let indices = bytemuck::cast_slice(&slot.mesh.indices);
            let mesh = GpuMesh {
                version: slot.version,
                vertices: buffer(&self.device, vertices, D3D11_BIND_VERTEX_BUFFER)?,
                indices: buffer(&self.device, indices, D3D11_BIND_INDEX_BUFFER)?,
                count: slot.mesh.indices.len() as u32,
            };
            if index < self.meshes.len() {
                self.meshes[index] = mesh;
            } else {
                self.meshes.push(mesh);
            }
        }
        Ok(())
    }

    fn draw_meshes(&self, ctx: &ID3D11DeviceContext, draws: &[DrawSpec]) {
        for draw in draws {
            let mesh = &self.meshes[draw.mesh];
            let object = object_data(draw);
            // SAFETY: the object buffer has the size of `ObjectData`; the mesh buffers are alive
            // and hold `Vertex` and `u32` elements.
            unsafe {
                ctx.UpdateSubresource(&self.object, 0, None, (&raw const object).cast(), 0, 0);
                ctx.IASetVertexBuffers(
                    0,
                    1,
                    Some(&Some(mesh.vertices.clone())),
                    Some(&(size_of::<Vertex>() as u32)),
                    Some(&0),
                );
                ctx.IASetIndexBuffer(&mesh.indices, DXGI_FORMAT_R32_UINT, 0);
                ctx.DrawIndexed(mesh.count, 0, 0);
            }
        }
    }

    fn new_shadow(&self, size: u32) -> Result<Shadow> {
        let bind = D3D11_BIND_DEPTH_STENCIL.0 | D3D11_BIND_SHADER_RESOURCE.0;
        let map = texture(
            &self.device,
            (size, size / 2),
            DXGI_FORMAT_R16_TYPELESS,
            1,
            bind,
            None,
        )?;
        let depth_view = D3D11_DEPTH_STENCIL_VIEW_DESC {
            Format: DXGI_FORMAT_D16_UNORM,
            ViewDimension: D3D11_DSV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let source_view = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R16_UNORM,
            ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                },
            },
        };
        let (mut view, mut source) = (None, None);
        // SAFETY: both views name formats that are compatible with the typeless map.
        unsafe {
            self.device
                .CreateDepthStencilView(&map, Some(&depth_view), Some(&mut view))?;
            self.device
                .CreateShaderResourceView(&map, Some(&source_view), Some(&mut source))?;
        }
        Ok(Shadow {
            size,
            key: Vec::new(),
            view: made(view)?,
            source: made(source)?,
        })
    }

    fn update_shadow(
        &mut self,
        ctx: &ID3D11DeviceContext,
        draws: &[DrawSpec],
        size: u32,
    ) -> Result<()> {
        if self.shadow.as_ref().is_none_or(|s| s.size != size) {
            self.shadow = Some(self.new_shadow(size)?);
        }
        let meshes = &self.meshes;
        let shadow = self.shadow.as_mut().context("shadow")?;
        let wanted = || {
            draws
                .iter()
                .map(|d| (meshes[d.mesh].version, d.model.to_cols_array()))
        };
        if shadow.key.iter().copied().eq(wanted()) {
            return Ok(());
        }
        shadow.key.clear();
        shadow.key.extend(wanted());
        let view = shadow.view.clone();
        viewport(ctx, size, size / 2);
        // SAFETY: all objects are alive and belong to the device of this context.
        unsafe {
            ctx.PSSetShaderResources(0, Some(&[None]));
            ctx.ClearDepthStencilView(&view, D3D11_CLEAR_DEPTH.0, 1.0, 0);
            ctx.OMSetRenderTargets(None, &view);
            ctx.OMSetDepthStencilState(&self.depth, 0);
            ctx.RSSetState(&self.shadow_raster);
            ctx.VSSetShader(&self.vs_shadow, None);
            ctx.PSSetShader(None, None);
        }
        self.draw_meshes(ctx, draws);
        Ok(())
    }

    fn update_target(&mut self, size: (u32, u32), wanted: u32) -> Result<()> {
        if self
            .target
            .as_ref()
            .is_some_and(|t| t.size == size && t.wanted == wanted)
        {
            return Ok(());
        }
        let device = &self.device;
        let samples = supported_samples(device, wanted);
        let color = texture(
            device,
            size,
            COLOR,
            samples,
            D3D11_BIND_RENDER_TARGET.0,
            None,
        )?;
        let depth = texture(
            device,
            size,
            DXGI_FORMAT_D32_FLOAT,
            samples,
            D3D11_BIND_DEPTH_STENCIL.0,
            None,
        )?;
        let bind = D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0;
        let resolved = texture(device, size, COLOR, 1, bind, None)?;
        let (mut rtv, mut dsv) = (None, None);
        // SAFETY: views of textures that were just made for this use.
        unsafe {
            device.CreateRenderTargetView(&color, None, Some(&mut rtv))?;
            device.CreateDepthStencilView(&depth, None, Some(&mut dsv))?;
        }
        self.target = Some(Target {
            size,
            wanted,
            samples,
            color,
            rtv: made(rtv)?,
            dsv: made(dsv)?,
            source: source(device, &resolved)?,
            resolved,
        });
        Ok(())
    }

    /// Reads the oldest timer if it is done, without waiting for it.
    fn gpu_time(&mut self, ctx: &ID3D11DeviceContext) -> Option<f32> {
        let next = self.next_timer;
        let timer = self.timers.get_mut(next).filter(|t| t.pending)?;
        let mut disjoint = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
        let (mut start, mut end) = (0u64, 0u64);
        let flags = D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32;
        let size = size_of_val(&disjoint) as u32;
        // SAFETY: each output has the size that Direct3D documents for its query.
        let asked = unsafe {
            ctx.GetData(
                &timer.disjoint,
                Some((&raw mut disjoint).cast()),
                size,
                flags,
            )
            .and_then(|()| ctx.GetData(&timer.start, Some((&raw mut start).cast()), 8, flags))
            .and_then(|()| ctx.GetData(&timer.end, Some((&raw mut end).cast()), 8, flags))
        };
        // Not ready is a success code too, so look at what was written.
        if asked.is_err() || end == 0 || disjoint.Frequency == 0 {
            return None;
        }
        timer.pending = false;
        (!disjoint.Disjoint.as_bool() && end >= start)
            .then(|| (end - start) as f32 * 1000.0 / disjoint.Frequency as f32)
    }
}

impl<S: Scene> Painter<S> {
    pub fn new(scene: S, quality: Quality) -> Self {
        Self {
            scene,
            gpu: RefCell::default(),
            draws: RefCell::default(),
            quality: Cell::new(quality),
            dirty: Cell::new(true),
            failed: Cell::new(false),
            cost: Cell::new(None),
            painted: Cell::new(0),
        }
    }

    /// The scene changed: draw it at the next present.
    pub fn invalidate(&self) {
        self.dirty.set(true);
    }

    pub fn set_quality(&self, quality: Quality) {
        if self.quality.get() != quality {
            self.quality.set(quality);
            self.dirty.set(true);
        }
    }

    pub fn take_cost(&self) -> Option<f32> {
        self.cost.take()
    }

    pub fn failed(&self) -> bool {
        self.failed.get()
    }

    pub fn painted(&self) -> u64 {
        self.painted.get()
    }

    /// Gives the memory back while the scene is out of sight.
    pub fn release(&self) {
        if let Some(gpu) = self.gpu.borrow_mut().as_mut() {
            gpu.target = None;
            gpu.shadow = None;
        }
        self.dirty.set(true);
    }

    fn draw(
        &self,
        device: &ID3D11Device,
        ctx: &ID3D11DeviceContext,
        size: (u32, u32),
    ) -> Result<ID3D11ShaderResourceView> {
        let mut slot = self.gpu.borrow_mut();
        if slot
            .as_ref()
            .is_none_or(|g| g.device.as_raw() != device.as_raw())
        {
            *slot = Some(Gpu::new(device)?);
            self.dirty.set(true);
        }
        let gpu = slot.as_mut().context("no device")?;
        let quality = self.quality.get();
        let scaled = |v: u32| ((v as f32 * quality.scale).round() as u32).max(1);
        let inner = (scaled(size.0), scaled(size.1));
        if let Some(target) = &gpu.target
            && !self.dirty.get()
            && target.size == inner
            && target.wanted == quality.samples
        {
            return Ok(target.source.clone());
        }
        let started = Instant::now();
        let measured = gpu.gpu_time(ctx);
        let aspect = size.0 as f32 / size.1 as f32;
        let mut draws = self.draws.borrow_mut();
        draws.clear();
        gpu.update_meshes(&self.scene.meshes())?;
        self.scene.draws(&mut draws);
        let frame = frame_data(
            &self.scene.frame(aspect, quality.packet_lights),
            aspect,
            &quality,
        );
        gpu.update_target(inner, quality.samples)?;

        let next = gpu.next_timer;
        let timing = gpu.timers.get(next).is_some_and(|t| !t.pending);
        let previous;
        let buffers = [Some(gpu.frame.clone()), Some(gpu.object.clone())];
        // SAFETY: every object belongs to this device and is alive for the whole block; the
        // constant buffer has the size of the struct copied into it.
        unsafe {
            if timing {
                ctx.Begin(&gpu.timers[next].disjoint);
                ctx.End(&gpu.timers[next].start);
            }
            previous = ctx.RSGetState().ok();
            ctx.UpdateSubresource(&gpu.frame, 0, None, (&raw const frame).cast(), 0, 0);
            ctx.VSSetConstantBuffers(0, Some(&buffers));
            ctx.PSSetConstantBuffers(0, Some(&buffers));
            ctx.IASetInputLayout(&gpu.layout);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            ctx.OMSetBlendState(None, None, u32::MAX);
        }
        gpu.update_shadow(ctx, &draws, quality.shadow_size)?;

        let target = gpu.target.as_ref().context("target")?;
        let shadow = gpu.shadow.as_ref().context("shadow")?;
        viewport(ctx, inner.0, inner.1);
        // SAFETY: as above.
        unsafe {
            ctx.ClearRenderTargetView(&target.rtv, &[0.0; 4]);
            ctx.ClearDepthStencilView(&target.dsv, D3D11_CLEAR_DEPTH.0, 1.0, 0);
            ctx.OMSetRenderTargets(Some(&[Some(target.rtv.clone())]), &target.dsv);
            ctx.OMSetDepthStencilState(&gpu.depth, 0);
            ctx.RSSetState(&gpu.raster);
            let sources = [Some(shadow.source.clone()), Some(gpu.land.clone())];
            ctx.PSSetShaderResources(0, Some(&sources));
            ctx.PSSetSamplers(0, Some(&gpu.samplers));
            ctx.VSSetShader(&gpu.vs, None);
            ctx.PSSetShader(&gpu.ps, None);
        }
        gpu.draw_meshes(ctx, &draws);
        // SAFETY: as above.
        unsafe {
            ctx.IASetInputLayout(None);
            ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            ctx.OMSetBlendState(&gpu.over, None, u32::MAX);
            ctx.OMSetDepthStencilState(&gpu.depth_read, 0);
            ctx.VSSetShader(&gpu.vs_ground, None);
            ctx.PSSetShader(&gpu.ps_ground, None);
            ctx.Draw(4, 0);

            ctx.OMSetRenderTargets(None, None);
            ctx.OMSetDepthStencilState(None, 0);
            ctx.OMSetBlendState(None, None, u32::MAX);
            ctx.PSSetShaderResources(0, Some(&[None, None]));
            if target.samples > 1 {
                ctx.ResolveSubresource(&target.resolved, 0, &target.color, 0, COLOR);
            } else {
                ctx.CopyResource(&target.resolved, &target.color);
            }
            ctx.RSSetState(previous.as_ref());
            if timing {
                ctx.End(&gpu.timers[next].end);
                ctx.End(&gpu.timers[next].disjoint);
            }
        }
        let view = target.source.clone();
        if timing {
            gpu.timers[next].pending = true;
            gpu.next_timer = (next + 1) % TIMERS;
        }
        self.dirty.set(false);
        self.painted.set(self.painted.get() + 1);
        let cpu = started.elapsed().as_secs_f32() * 1000.0;
        self.cost.set(Some(measured.unwrap_or(0.0).max(cpu)));
        Ok(view)
    }
}

impl<S: Scene> D3d11Painter for Painter<S> {
    fn paint(
        &self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        size: Size<DevicePixels>,
    ) -> Result<ID3D11ShaderResourceView> {
        let size = (size.width.0.max(1) as u32, size.height.0.max(1) as u32);
        if !self.failed.get() {
            match self.draw(device, context, size) {
                Ok(view) => return Ok(view),
                // An error here would take the whole window with it. The view switches to the
                // flat drawing at the next render instead.
                Err(error) => {
                    eprintln!("3D is off: {error:#}");
                    self.failed.set(true);
                    *self.gpu.borrow_mut() = None;
                }
            }
        }
        let bind = D3D11_BIND_SHADER_RESOURCE.0;
        source(
            device,
            &texture(device, (1, 1), COLOR, 1, bind, Some(&[0; 4]))?,
        )
    }
}
