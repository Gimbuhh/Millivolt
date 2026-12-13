//! Draws the Cold Current window's picture: the latest scene frame letterboxed into the window
//! (the full-size or the light-size picture, scaled to fit), then the HUD's header and footer on
//! top. One full-window draw plus two small quads, read straight from GPU memory: nothing is
//! copied back to the CPU.
//!
//! The scene target holds linear tonemapped colour in `Rgba8Unorm`, and the HUD is premultiplied
//! sRGB from Direct2D. On a plain (non-sRGB) surface the shader encodes the scene to sRGB and
//! blends the HUD in sRGB, exactly as Direct2D would. An sRGB-only surface gets linear output
//! instead.

use millivolt_overlay::bench_hud::HudPart;
use wgpu::util::DeviceExt;

/// The full-size scene's shape.
const SCENE: (f32, f32) = (
    crate::gpu::TARGET_WIDTH as f32,
    crate::gpu::TARGET_HEIGHT as f32,
);
/// The HUD's header and footer.
const MAX_PARTS: usize = 2;

const SHADER: &str = r#"
struct Params { size: vec2f, encode: f32, sharp: f32, view: vec4f };
struct Part { src: vec4f, dst: vec4f };
struct Parts { p: array<Part, 2> };
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var scene: texture_2d<f32>;
@group(0) @binding(2) var smp: sampler;
@group(0) @binding(3) var hud: texture_2d<f32>;
@group(0) @binding(4) var<uniform> parts: Parts;

fn to_srgb(c: vec3f) -> vec3f {
    return select(1.055 * pow(c, vec3f(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3f(0.0031308));
}
fn to_linear(c: vec3f) -> vec3f {
    return select(pow((c + 0.055) / 1.055, vec3f(2.4)), c / 12.92, c <= vec3f(0.04045));
}

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4f(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

// Catmull-Rom bicubic from five bilinear taps: scales the light-size picture up sharper than
// plain bilinear filtering, so it looks closer to the full-size one.
fn bicubic(uv: vec2f) -> vec3f {
    let size = vec2f(textureDimensions(scene));
    let pos = uv * size;
    let tc = floor(pos - 0.5) + 0.5;
    let f = pos - tc;
    let w0 = f * (-0.5 + f * (1.0 - 0.5 * f));
    let w1 = 1.0 + f * f * (-2.5 + 1.5 * f);
    let w2 = f * (0.5 + f * (2.0 - 1.5 * f));
    let w3 = f * f * (-0.5 + 0.5 * f);
    let w12 = w1 + w2;
    let t0 = (tc - 1.0) / size;
    let t3 = (tc + 2.0) / size;
    let t12 = (tc + w2 / w12) / size;
    let c = textureSampleLevel(scene, smp, vec2f(t12.x, t0.y), 0.0).rgb * (w12.x * w0.y)
        + textureSampleLevel(scene, smp, vec2f(t0.x, t12.y), 0.0).rgb * (w0.x * w12.y)
        + textureSampleLevel(scene, smp, t12, 0.0).rgb * (w12.x * w12.y)
        + textureSampleLevel(scene, smp, vec2f(t3.x, t12.y), 0.0).rgb * (w3.x * w12.y)
        + textureSampleLevel(scene, smp, vec2f(t12.x, t3.y), 0.0).rgb * (w12.x * w3.y);
    let w = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return c / w;
}

@fragment
fn fs_scene(@builtin(position) p: vec4f) -> @location(0) vec4f {
    // #070A0E around the scene.
    var c = vec3f(0.0275, 0.0392, 0.0549);
    let uv = (p.xy - params.view.xy) / params.view.zw;
    if (all(uv >= vec2f(0.0)) && all(uv <= vec2f(1.0))) {
        var linear = textureSampleLevel(scene, smp, uv, 0.0).rgb;
        if (params.sharp > 0.5) {
            linear = bicubic(uv);
        }
        c = to_srgb(clamp(linear, vec3f(0.0), vec3f(1.0)));
    }
    if (params.encode < 0.5) {
        c = to_linear(c);
    }
    return vec4f(c, 1.0);
}

struct PartOut { @builtin(position) pos: vec4f, @location(0) @interpolate(flat) part: u32 };

@vertex
fn vs_part(@builtin(vertex_index) v: u32, @builtin(instance_index) i: u32) -> PartOut {
    var corners = array<vec2f, 6>(
        vec2f(0.0, 0.0), vec2f(1.0, 0.0), vec2f(0.0, 1.0),
        vec2f(0.0, 1.0), vec2f(1.0, 0.0), vec2f(1.0, 1.0),
    );
    let part = parts.p[i];
    let px = part.dst.xy + corners[v] * part.src.zw;
    let ndc = vec2f(px.x / params.size.x * 2.0 - 1.0, 1.0 - px.y / params.size.y * 2.0);
    return PartOut(vec4f(ndc, 0.0, 1.0), i);
}

@fragment
fn fs_part(input: PartOut) -> @location(0) vec4f {
    let part = parts.p[input.part];
    let texel = vec2i(floor(input.pos.xy - part.dst.xy + part.src.xy));
    var c = textureLoad(hud, texel, 0);
    if (params.encode < 0.5 && c.a > 0.0) {
        c = vec4f(to_linear(c.rgb / c.a) * c.a, c.a);
    }
    return c;
}
"#;

/// Where the 16:9 scene goes in a `width` × `height` window: `[x, y, width, height]`.
pub fn letterbox(width: u32, height: u32) -> [f32; 4] {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let s = (w / SCENE.0).min(h / SCENE.1);
    let (vw, vh) = (SCENE.0 * s, SCENE.1 * s);
    [(w - vw) / 2.0, (h - vh) / 2.0, vw, vh]
}

pub struct Presenter {
    scene_pipeline: wgpu::RenderPipeline,
    part_pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    parts: wgpu::Buffer,
    /// The full-size and light-size scene pictures.
    scenes: [wgpu::TextureView; 2],
    hud: wgpu::Texture,
    hud_size: (u32, u32),
    part_count: u32,
    /// One bind group per scene picture.
    binds: [wgpu::BindGroup; 2],
    encode: bool,
}

impl Presenter {
    /// `scenes` are Cold Current's full-size and light-size pictures; `format` is the surface's
    /// (or the off-screen target's).
    pub fn new(
        device: &wgpu::Device,
        scenes: [&wgpu::TextureView; 2],
        format: wgpu::TextureFormat,
    ) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("present"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let texture = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("present"),
            entries: &[
                uniform(0),
                texture(1, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture(3, false),
                uniform(4),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("present"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |vs: &str, fs: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("present"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let scene_pipeline = pipeline("vs_full", "fs_scene", None);
        let part_pipeline = pipeline(
            "vs_part",
            "fs_part",
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("present"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("present-params"),
            size: 32,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let parts = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("present-parts"),
            contents: &[0u8; MAX_PARTS * 32],
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let hud = hud_texture(device, 1, 1);
        let binds =
            scenes.map(|scene| bind_group(device, &layout, &params, scene, &sampler, &hud, &parts));
        Self {
            scene_pipeline,
            part_pipeline,
            layout,
            sampler,
            params,
            parts,
            scenes: scenes.map(Clone::clone),
            hud,
            hud_size: (1, 1),
            part_count: 0,
            binds,
            encode: format.remove_srgb_suffix() == format,
        }
    }

    /// Replaces the HUD image (premultiplied BGRA) and the parts drawn from it.
    pub fn set_hud(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        bgra: &[u8],
        parts: &[HudPart],
    ) {
        if width == 0 || height == 0 || bgra.len() != (width * height * 4) as usize {
            self.part_count = 0;
            return;
        }
        let limit = device.limits().max_texture_dimension_2d;
        if width > limit || height > limit {
            self.part_count = 0;
            return;
        }
        if self.hud_size != (width, height) {
            self.hud = hud_texture(device, width, height);
            self.binds = [0, 1].map(|i| {
                bind_group(
                    device,
                    &self.layout,
                    &self.params,
                    &self.scenes[i],
                    &self.sampler,
                    &self.hud,
                    &self.parts,
                )
            });
            self.hud_size = (width, height);
        }
        queue.write_texture(
            self.hud.as_image_copy(),
            bgra,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        let mut data = Vec::with_capacity(MAX_PARTS * 32);
        let mut count = 0;
        for part in parts.iter().take(MAX_PARTS) {
            let [x, y, w, h] = part.src;
            // Never read outside the image.
            if w == 0 || h == 0 || x + w > width || y + h > height {
                continue;
            }
            for v in [
                x as f32,
                y as f32,
                w as f32,
                h as f32,
                part.dst[0] as f32,
                part.dst[1] as f32,
                0.0,
                0.0,
            ] {
                data.extend_from_slice(&v.to_le_bytes());
            }
            count += 1;
        }
        if !data.is_empty() {
            queue.write_buffer(&self.parts, 0, &data);
        }
        self.part_count = count;
    }

    /// Records the picture for a `size` target, from the light-size scene picture when `light`.
    pub fn encode(
        &self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        light: bool,
    ) {
        let view = letterbox(size.0, size.1);
        let floats = [
            size.0 as f32,
            size.1 as f32,
            if self.encode { 1.0 } else { 0.0 },
            if light { 1.0 } else { 0.0 },
            view[0],
            view[1],
            view[2],
            view[3],
        ];
        let mut params = [0u8; 32];
        for (i, v) in floats.iter().enumerate() {
            params[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&self.params, 0, &params);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("present"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_bind_group(0, &self.binds[usize::from(light)], &[]);
        pass.set_pipeline(&self.scene_pipeline);
        pass.draw(0..3, 0..1);
        if self.part_count > 0 {
            pass.set_pipeline(&self.part_pipeline);
            pass.draw(0..6, 0..self.part_count);
        }
    }
}

fn hud_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("hud"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Bgra8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    params: &wgpu::Buffer,
    scene: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    hud: &wgpu::Texture,
    parts: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let hud_view = hud.create_view(&wgpu::TextureViewDescriptor::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("present"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(scene),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(&hud_view),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: parts.as_entire_binding(),
            },
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::letterbox;

    #[test]
    fn the_scene_keeps_its_shape_in_any_window() {
        assert_eq!(letterbox(2560, 1440), [0.0, 0.0, 2560.0, 1440.0]);
        assert_eq!(letterbox(1920, 1200), [0.0, 60.0, 1920.0, 1080.0]);
        assert_eq!(letterbox(1000, 360), [180.0, 0.0, 640.0, 360.0]);
    }
}
