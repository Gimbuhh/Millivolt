//! Headless render passes. The host owns the device, submission and any readback.
//!
//! The scene can render at several resolutions. Each resolution has its own render targets, so a
//! smaller one costs less GPU time per frame: the light loads draw Cold Current at a fraction of
//! the full size instead of pausing it.
use super::scene::{Draw, FRAMES, Frame, POSE, Scene};
use wgpu::{self as w, util::DeviceExt};

/// The render targets of one resolution.
struct Targets {
    msaa: w::TextureView,
    /// The resolved HDR picture.
    view: w::TextureView,
    depth: w::TextureView,
    /// The post pass reads `view` through this.
    inputs: w::BindGroup,
}

pub struct Renderer {
    vertices: w::Buffer,
    instances: w::Buffer,
    indices: w::Buffer,
    poses: w::Buffer,
    pose: w::Buffer,
    /// One entry per resolution passed to [`Renderer::new`], in that order.
    targets: Vec<Targets>,
    shadow_view: w::TextureView,
    shadow: w::RenderPipeline,
    motes: w::RenderPipeline,
    mote_bind: w::BindGroup,
    sky: w::RenderPipeline,
    mesh: w::RenderPipeline,
    post: w::RenderPipeline,
    shadow_bind: w::BindGroup,
    sky_bind: w::BindGroup,
    mesh_bind: w::BindGroup,
    draws: [Vec<Draw>; 2],
    rooms: [u32; FRAMES],
}
impl Renderer {
    /// `sizes` lists the resolutions the scene can render at; [`Renderer::encode`] picks one by
    /// its index. The output of each must have the same size.
    pub fn new(
        device: &w::Device,
        scene: Scene<'_>,
        sizes: &[w::Extent3d],
        format: w::TextureFormat,
    ) -> Self {
        let buffer = |contents: &[u8], usage| {
            device.create_buffer_init(&w::util::BufferInitDescriptor {
                label: None,
                contents,
                usage,
            })
        };
        let vertices = buffer(scene.vertices, w::BufferUsages::VERTEX);
        let instances = buffer(scene.instances, w::BufferUsages::VERTEX);
        let indices = buffer(scene.indices, w::BufferUsages::INDEX);
        let pose = buffer(
            &[0; POSE],
            w::BufferUsages::UNIFORM | w::BufferUsages::COPY_DST,
        );
        let hdr = w::TextureFormat::Rgba16Float;
        let module = device.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("Cold Current"),
            source: w::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
        });
        const LAYOUTS: [w::VertexBufferLayout; 2] = [
            w::VertexBufferLayout {
                array_stride: 24,
                step_mode: w::VertexStepMode::Vertex,
                attributes: &w::vertex_attr_array![0=>Float32x3,1=>Snorm8x4,2=>Unorm8x4,3=>Unorm8x4],
            },
            w::VertexBufferLayout {
                array_stride: 64,
                step_mode: w::VertexStepMode::Instance,
                attributes: &w::vertex_attr_array![4=>Float32x4,5=>Float32x4,6=>Float32x4,7=>Float32x4],
            },
        ];
        let layouts = LAYOUTS.map(Some);
        let shadow_view = device
            .create_texture(&w::TextureDescriptor {
                label: Some("Key light depth"),
                size: w::Extent3d {
                    width: 1536,
                    height: 1536,
                    depth_or_array_layers: 1,
                },
                format: w::TextureFormat::Depth32Float,
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                view_formats: &[],
                texture_binding_view_dimension: None,
                usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::TEXTURE_BINDING,
            })
            .create_view(&Default::default());
        let sampler = device.create_sampler(&w::SamplerDescriptor {
            compare: Some(w::CompareFunction::LessEqual),
            min_filter: w::FilterMode::Linear,
            mag_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let shadow = device.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("Key light"),
            layout: None,
            vertex: w::VertexState {
                module: &module,
                entry_point: Some("shadow_vs"),
                compilation_options: Default::default(),
                buffers: &layouts,
            },
            primitive: Default::default(),
            depth_stencil: Some(w::DepthStencilState {
                format: w::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(w::CompareFunction::Less),
                stencil: Default::default(),
                bias: w::DepthBiasState {
                    constant: 2,
                    slope_scale: 1.6,
                    clamp: 0.,
                },
            }),
            multisample: Default::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        let bindings = [
            w::BindGroupEntry {
                binding: 0,
                resource: pose.as_entire_binding(),
            },
            w::BindGroupEntry {
                binding: 1,
                resource: w::BindingResource::TextureView(&shadow_view),
            },
            w::BindGroupEntry {
                binding: 2,
                resource: w::BindingResource::Sampler(&sampler),
            },
        ];
        let shadow_bind = device.create_bind_group(&w::BindGroupDescriptor {
            label: None,
            layout: &shadow.get_bind_group_layout(0),
            entries: &bindings[..1],
        });
        let pipeline = |sky: bool, motes: bool| {
            let p = device.create_render_pipeline(&w::RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: w::VertexState {
                    module: &module,
                    entry_point: Some(if motes {
                        "mote_vs"
                    } else if sky {
                        "sky_vs"
                    } else {
                        "vs"
                    }),
                    compilation_options: Default::default(),
                    buffers: if sky { &[] } else { &layouts },
                },
                primitive: Default::default(),
                depth_stencil: Some(w::DepthStencilState {
                    format: w::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(!sky),
                    depth_compare: Some(w::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: w::MultisampleState {
                    count: 4,
                    ..Default::default()
                },
                fragment: Some(w::FragmentState {
                    module: &module,
                    entry_point: Some(if motes {
                        "mote_fs"
                    } else if sky {
                        "sky_fs"
                    } else {
                        "fs"
                    }),
                    compilation_options: Default::default(),
                    targets: &[Some(hdr.into())],
                }),
                multiview_mask: None,
                cache: None,
            });
            let bind = device.create_bind_group(&w::BindGroupDescriptor {
                label: None,
                layout: &p.get_bind_group_layout(0),
                entries: if sky { &bindings[..1] } else { &bindings },
            });
            (p, bind)
        };
        let (sky, sky_bind) = pipeline(true, false);
        let (motes, mote_bind) = pipeline(true, true);
        let (mesh, mesh_bind) = pipeline(false, false);
        let post_module = device.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("Lens"),
            source: w::ShaderSource::Wgsl(include_str!("post.wgsl").into()),
        });
        let post = device.create_render_pipeline(&w::RenderPipelineDescriptor {
            label: Some("Lens"),
            layout: None,
            vertex: w::VertexState {
                module: &module,
                entry_point: Some("full_screen"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(w::FragmentState {
                module: &post_module,
                entry_point: Some("resolve"),
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let post_layout = post.get_bind_group_layout(0);
        // Smaller sizes filter between texels to keep the effects' reach (`post.wgsl`).
        let filter = device.create_sampler(&w::SamplerDescriptor {
            min_filter: w::FilterMode::Linear,
            mag_filter: w::FilterMode::Linear,
            ..Default::default()
        });
        let targets = sizes
            .iter()
            .map(|&size| {
                let texture = |format, usage, sample_count| {
                    device
                        .create_texture(&w::TextureDescriptor {
                            label: None,
                            size,
                            mip_level_count: 1,
                            sample_count,
                            dimension: w::TextureDimension::D2,
                            format,
                            usage,
                            view_formats: &[],
                            texture_binding_view_dimension: None,
                        })
                        .create_view(&Default::default())
                };
                let view = texture(
                    hdr,
                    w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::TEXTURE_BINDING,
                    1,
                );
                let inputs = device.create_bind_group(&w::BindGroupDescriptor {
                    label: None,
                    layout: &post_layout,
                    entries: &[
                        w::BindGroupEntry {
                            binding: 0,
                            resource: w::BindingResource::TextureView(&view),
                        },
                        w::BindGroupEntry {
                            binding: 1,
                            resource: w::BindingResource::Sampler(&filter),
                        },
                    ],
                });
                Targets {
                    msaa: texture(hdr, w::TextureUsages::RENDER_ATTACHMENT, 4),
                    view,
                    depth: texture(
                        w::TextureFormat::Depth32Float,
                        w::TextureUsages::RENDER_ATTACHMENT,
                        4,
                    ),
                    inputs,
                }
            })
            .collect();

        let rooms = scene.rooms;
        let poses = buffer(scene.poses, w::BufferUsages::COPY_SRC);
        // Preserve draw order and share GPU buffers across both rooms.
        let draws = [1, 2].map(|room| {
            scene
                .draws
                .iter()
                .filter(|d| d.layer == 0 || d.layer == room)
                .cloned()
                .collect()
        });
        Self {
            vertices,
            instances,
            indices,
            poses,
            pose,
            targets,
            shadow_view,
            shadow,
            motes,
            mote_bind,
            sky,
            mesh,
            post,
            shadow_bind,
            sky_bind,
            mesh_bind,
            draws,
            rooms,
        }
    }
    fn geometry(&self, pass: &mut w::RenderPass<'_>, room: u32) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_vertex_buffer(1, self.instances.slice(..));
        pass.set_index_buffer(self.indices.slice(..), w::IndexFormat::Uint32);
        for draw in &self.draws[room as usize - 1] {
            pass.draw_indexed(draw.indices.clone(), 0, draw.instances.clone());
        }
    }
    /// Copy the pose in command order so multiple frames can share a submission. `size` indexes
    /// the resolutions given to [`Renderer::new`], and `output` must have that resolution.
    pub fn encode(
        &self,
        encoder: &mut w::CommandEncoder,
        size: usize,
        output: &w::TextureView,
        frame: usize,
        section: u8,
    ) -> Result<(), &'static str> {
        let targets = self.targets.get(size).ok_or("No such render size")?;
        let Frame { room, offset } =
            Frame::lookup(&self.rooms, frame).ok_or("Frame outside the baked route")?;
        encoder.copy_buffer_to_buffer(&self.poses, offset, &self.pose, 0, POSE as u64);
        {
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                label: Some("Shadow map"),
                color_attachments: &[],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &self.shadow_view,
                    depth_ops: Some(w::Operations {
                        load: w::LoadOp::Clear(1.),
                        store: w::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.shadow);
            pass.set_bind_group(0, &self.shadow_bind, &[]);
            self.geometry(&mut pass, room);
        }
        {
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: &targets.msaa,
                    depth_slice: None,
                    resolve_target: Some(&targets.view),
                    ops: w::Operations {
                        load: w::LoadOp::Clear(w::Color::BLACK),
                        store: w::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(w::RenderPassDepthStencilAttachment {
                    view: &targets.depth,
                    depth_ops: Some(w::Operations {
                        load: w::LoadOp::Clear(1.),
                        store: w::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.mesh);
            pass.set_bind_group(0, &self.mesh_bind, &[]);
            self.geometry(&mut pass, room);
            pass.set_pipeline(&self.sky);
            pass.set_bind_group(0, &self.sky_bind, &[]);
            pass.draw(0..3, 0..1);
            pass.set_pipeline(&self.motes);
            pass.set_bind_group(0, &self.mote_bind, &[]);
            pass.draw(
                0..3,
                0..match section {
                    3 => 65536,
                    4 => 32768,
                    _ if size == 0 => 4096,
                    _ => 512,
                },
            );
        }
        {
            let mut pass = encoder.begin_render_pass(&w::RenderPassDescriptor {
                color_attachments: &[Some(w::RenderPassColorAttachment {
                    view: output,
                    depth_slice: None,
                    resolve_target: None,
                    ops: w::Operations {
                        load: w::LoadOp::Clear(w::Color::BLACK),
                        store: w::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.post);
            pass.set_bind_group(0, &targets.inputs, &[]);
            let quality = u32::from(matches!(section, 1 | 4));
            pass.draw(0..3, quality..quality + 1);
        }

        Ok(())
    }
}
