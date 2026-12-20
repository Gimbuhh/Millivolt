//! The `wgpu` workload (benchmark Mode B and the stress test). Renders Cold Current or Classic into
//! an off-screen 2560×1440 target at an uncapped rate (no vsync, never mistaken for a game),
//! streams a 64 MiB buffer copy for memory load, and runs an integer check kernel that compares
//! every element against a CPU reference and counts mismatches (calculation errors). The visible
//! scene's window shows the latest Cold Current picture separately (`display.rs`), at most 60
//! times a second.
//!
//! Cold Current draws every frame of every load. Heavy and game-like frames render it at the
//! full size; light frames render it at a fraction of the size ([`LIGHT_DIVISOR`]), so the scene
//! keeps moving while the card runs a light load. Classic keeps its raymarch shader throughout.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use wgpu::util::DeviceExt;

/// NVIDIA's PCI vendor id.
pub const NVIDIA_VENDOR_ID: u32 = 0x10DE;
pub const TARGET_WIDTH: u32 = 2560;
pub const TARGET_HEIGHT: u32 = 1440;
/// Raymarch steps per pixel for Classic's heavy and light frames.
pub const HEAVY_STEPS: u32 = 256;
pub const LIGHT_STEPS: u32 = 8;
/// Cold Current's light frames render at the full size divided by this, in each direction
/// (853×480). Measured 2026-12-12 (RTX 5070 Ti, stock, `route_check::nvidia_loads`): in the
/// stress test's 30/20 ms bursts they held 2797–2805 MHz at 151–154 W, where Classic's light
/// frames held 2797–2805 MHz at 164–173 W. A quarter held the same clock at 144 W; a half let
/// it sag to 2782 MHz at 182 W.
pub const LIGHT_DIVISOR: u32 = 3;
/// Check kernel: 1 Mi elements × 256 chained hashes per heavy frame.
pub const CHECK_COUNT: u32 = 1 << 20;
pub const CHECK_ROUNDS: u32 = 256;
/// Light stress frames check this many elements, so the top of the curve is checked too
/// without adding real load.
pub const LIGHT_CHECK_COUNT: u32 = CHECK_COUNT / 16;
/// Memory-load copy per heavy frame.
pub const COPY_BYTES: u64 = 64 * 1024 * 1024;
/// A frame that takes longer than this means the GPU stopped responding.
pub const FRAME_TIMEOUT: Duration = Duration::from_secs(5);

/// What one frame renders.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameLoad {
    Scored(u8),
    /// The full scene, the whole calculation check and the memory copy.
    Heavy,
    /// The light scene only (Mode B Phase 1 light segments and the stress test's load steps):
    /// Cold Current at the light size, or a few Classic raymarch steps.
    Light,
    /// The light scene plus a small part of the calculation check (stress test light load).
    LightChecked,
    /// One evenly paced frame of the stress test's game-like load: Cold Current at the full size
    /// (or `steps` Classic raymarch steps), a small part of the calculation check and the memory
    /// copy. The copy keeps the card in P0 at medium clocks; without memory traffic the driver
    /// drops to P5/P8 instead.
    Paced {
        steps: u32,
    },
}

const SHADER: &str = r#"
struct Params { time: f32, steps: u32, seed: f32, pad: f32 };
@group(0) @binding(0) var<uniform> params: Params;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    return vec4<f32>(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
}

fn sdf(p: vec3<f32>) -> f32 {
    let q = p - round(p / 2.0) * 2.0;
    let wobble = 0.08 * sin(params.seed + p.z * 1.7) * cos(p.x * 1.3 + params.time);
    let sphere = length(q) - 0.42 - wobble;
    let b = abs(q) - vec3<f32>(0.28, 0.28, 0.28);
    let boxd = length(max(b, vec3<f32>(0.0))) + min(max(b.x, max(b.y, b.z)), 0.0) - 0.04;
    let k = 0.25;
    let h = clamp(0.5 + 0.5 * (boxd - sphere) / k, 0.0, 1.0);
    return mix(boxd, sphere, h) - k * h * (1.0 - h);
}

@fragment
fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = (pos.xy / vec2<f32>(2560.0, 1440.0)) * 2.0 - 1.0;
    let ro = vec3<f32>(sin(params.time * 0.3), cos(params.time * 0.2), params.time);
    let rd = normalize(vec3<f32>(uv.x * 1.7778, uv.y, 1.6));
    var t = 0.0;
    var glow = 0.0;
    // No early exit: every pixel costs the same, so the load is identical frame to frame.
    for (var i = 0u; i < params.steps; i = i + 1u) {
        let d = sdf(ro + rd * t);
        glow = glow + 0.015 / (0.04 + abs(d));
        t = t + max(abs(d) * 0.6, 0.012);
    }
    return vec4<f32>(fract(glow * 0.003), fract(t * 0.05), 0.4, 1.0);
}

struct CheckParams { seed: u32, rounds: u32, count: u32, pad: u32 };
@group(0) @binding(0) var<storage, read> expected: array<u32>;
@group(0) @binding(1) var<storage, read_write> errors: atomic<u32>;
@group(0) @binding(2) var<uniform> cparams: CheckParams;

fn pcg(x: u32) -> u32 {
    let v = x * 747796405u + 2891336453u;
    let w = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (w >> 22u) ^ w;
}

@compute @workgroup_size(256)
fn check(@builtin(global_invocation_id) gid: vec3<u32>) {
    let idx = gid.x;
    if (idx >= cparams.count) {
        return;
    }
    var x = cparams.seed ^ idx;
    for (var i = 0u; i < cparams.rounds; i = i + 1u) {
        x = pcg(x + i);
    }
    if (x != expected[idx]) {
        atomicAdd(&errors, 1u);
    }
}
"#;

/// Why the GPU work stopped.
#[derive(Debug)]
pub enum GpuFailure {
    DeviceLost(String),
    /// A frame did not finish within [`FRAME_TIMEOUT`]: the GPU hung.
    Stalled(String),
    Error(String),
}

pub struct Gpu {
    route: Option<crate::cold_current::Renderer>,
    /// Kept for the visible scene's window surface (`None` for test adapters).
    instance: Option<wgpu::Instance>,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    /// The full-size picture (Cold Current or Classic).
    target_view: wgpu::TextureView,
    /// Cold Current's light-size picture (`None` for Classic).
    light_view: Option<wgpu::TextureView>,
    /// Whether the latest Cold Current frame went to `light_view`.
    light_latest: AtomicBool,
    render_pipeline: wgpu::RenderPipeline,
    render_bind: wgpu::BindGroup,
    params: wgpu::Buffer,
    check_pipeline: wgpu::ComputePipeline,
    check_bind: wgpu::BindGroup,
    errors: wgpu::Buffer,
    errors_readback: wgpu::Buffer,
    copy_src: wgpu::Buffer,
    copy_dst: wgpu::Buffer,
    /// Auto-tune's memory bandwidth load, allocated on first use.
    bandwidth: OnceLock<crate::bandwidth::Bandwidth>,
    lost: Arc<Mutex<Option<String>>>,
    uncaptured: Arc<Mutex<Option<String>>>,
    pub adapter_name: String,
    pub backend: String,
    seed_f: f32,
}

impl Gpu {
    /// Picks the NVIDIA adapter (DX12 first, Vulkan as fallback) and builds every resource.
    pub fn new(seed: u64, expected: &[u32]) -> Result<Self, String> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12 | wgpu::Backends::VULKAN;
        // FXC needs no extra DLL and never searches PATH for dxcompiler.dll.
        desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
        let instance = wgpu::Instance::new(desc);

        let mut adapter = None;
        for backends in [wgpu::Backends::DX12, wgpu::Backends::VULKAN] {
            let mut found: Vec<wgpu::Adapter> =
                pollster::block_on(instance.enumerate_adapters(backends))
                    .into_iter()
                    .filter(|a| a.get_info().vendor == NVIDIA_VENDOR_ID)
                    .collect();
            found.sort_by_key(|a| {
                !matches!(a.get_info().device_type, wgpu::DeviceType::DiscreteGpu)
            });
            if let Some(a) = found.into_iter().next() {
                adapter = Some(a);
                break;
            }
        }
        let adapter = adapter.ok_or_else(|| {
            "No NVIDIA graphics card was found for the benchmark workload.".to_string()
        })?;
        let mut gpu = Self::from_adapter(&adapter, seed, expected)?;
        gpu.instance = Some(instance);
        Ok(gpu)
    }

    pub(super) fn from_adapter(
        adapter: &wgpu::Adapter,
        seed: u64,
        expected: &[u32],
    ) -> Result<Self, String> {
        let info = adapter.get_info();

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("millivolt-bench"),
            required_limits: wgpu::Limits {
                max_buffer_size: crate::bandwidth::BYTES,
                max_storage_buffer_binding_size: crate::bandwidth::CHUNK,
                ..wgpu::Limits::default()
            },
            ..Default::default()
        }))
        .map_err(|e| format!("The graphics card refused the benchmark device: {e}"))?;

        let lost = Arc::new(Mutex::new(None));
        let lost_cb = Arc::clone(&lost);
        device.set_device_lost_callback(move |reason, message| {
            if let Ok(mut g) = lost_cb.lock() {
                *g = Some(format!("{reason:?}: {message}"));
            }
        });
        let uncaptured = Arc::new(Mutex::new(None));
        let uncaptured_cb = Arc::clone(&uncaptured);
        device.on_uncaptured_error(Arc::new(move |err: wgpu::Error| {
            if let Ok(mut g) = uncaptured_cb.lock()
                && g.is_none()
            {
                *g = Some(err.to_string());
            }
        }));

        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("millivolt-bench"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let target_view = picture(&device, "target", full_size());

        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("params"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let render_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scene"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let render_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scene"),
            layout: &render_pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            }],
        });

        let expected_bytes: Vec<u8> = expected.iter().flat_map(|v| v.to_le_bytes()).collect();
        let expected_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("expected"),
            contents: &expected_bytes,
            usage: wgpu::BufferUsages::STORAGE,
        });
        let errors = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("errors"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let errors_readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("errors-readback"),
            size: 4,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let check_seed = crate::check::check_seed(seed);
        let check_params: Vec<u8> = [check_seed, CHECK_ROUNDS, CHECK_COUNT, 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let check_params_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("check-params"),
            contents: &check_params,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let check_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("check"),
            layout: None,
            module: &module,
            entry_point: Some("check"),
            compilation_options: Default::default(),
            cache: None,
        });
        let check_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("check"),
            layout: &check_pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: expected_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: errors.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: check_params_buf.as_entire_binding(),
                },
            ],
        });
        let copy_usage = wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
        let copy_src = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("copy-src"),
            size: COPY_BYTES,
            usage: copy_usage,
            mapped_at_creation: false,
        });
        let copy_dst = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("copy-dst"),
            size: COPY_BYTES,
            usage: copy_usage,
            mapped_at_creation: false,
        });

        Ok(Self {
            route: None,
            instance: None,
            adapter: adapter.clone(),
            device,
            queue,
            target_view,
            light_view: None,
            light_latest: AtomicBool::new(false),
            render_pipeline,
            render_bind,
            params,
            check_pipeline,
            check_bind,
            errors,
            errors_readback,
            copy_src,
            copy_dst,
            bandwidth: OnceLock::new(),
            lost,
            uncaptured,
            adapter_name: info.name,
            backend: format!("{:?}", info.backend),
            seed_f: (seed % 10_000) as f32 / 100.0,
        })
    }

    pub fn with_scene(self, scene: millivolt_shared::WorkloadScene) -> Result<Self, String> {
        self.with_scene_at(scene, LIGHT_DIVISOR)
    }

    /// [`Gpu::with_scene`] with light frames at the full size divided by `light_divisor`.
    pub(crate) fn with_scene_at(
        mut self,
        scene: millivolt_shared::WorkloadScene,
        light_divisor: u32,
    ) -> Result<Self, String> {
        if scene != millivolt_shared::WorkloadScene::Classic {
            let bytes = crate::cold_current::load(&include_bytes!("cold_current/passage.ccz")[..])
                .map_err(|e| format!("Cannot unpack Cold Current: {e}"))?;
            let baked =
                crate::cold_current::Scene::decode(&bytes).ok_or("Invalid Cold Current scene")?;
            let light = light_size(light_divisor);
            self.route = Some(crate::cold_current::Renderer::new(
                &self.device,
                baked,
                &[full_size(), light],
                wgpu::TextureFormat::Rgba8Unorm,
            ));
            self.light_view = Some(picture(&self.device, "light target", light));
            self.health()
                .map_err(|e| format!("Cannot start Cold Current: {e:?}"))?;
        }
        Ok(self)
    }

    /// Test adapters come without an instance; window tests need one.
    #[cfg(test)]
    pub(super) fn with_instance(mut self, instance: wgpu::Instance) -> Self {
        self.instance = Some(instance);
        self
    }

    pub fn has_route(&self) -> bool {
        self.route.is_some()
    }

    pub fn instance(&self) -> Option<&wgpu::Instance> {
        self.instance.as_ref()
    }

    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// The full-size and light-size Cold Current pictures (linear colour, `Rgba8Unorm`), or
    /// `None` for Classic.
    pub fn scene_views(&self) -> Option<[&wgpu::TextureView; 2]> {
        Some([&self.target_view, self.light_view.as_ref()?])
    }

    /// Whether the latest Cold Current frame is the light-size picture.
    pub fn light_latest(&self) -> bool {
        self.light_latest.load(Ordering::Relaxed)
    }

    /// Fails if the device was lost or reported an error since the last call.
    pub fn health(&self) -> Result<(), GpuFailure> {
        if let Some(reason) = self.lost.lock().ok().and_then(|g| g.clone()) {
            return Err(GpuFailure::DeviceLost(reason));
        }
        if let Some(msg) = self.uncaptured.lock().ok().and_then(|g| g.clone()) {
            return Err(GpuFailure::Error(msg));
        }
        Ok(())
    }

    /// Encodes and submits one frame.
    /// `None` means the backend can't wait for a specific submission (then the newest one is awaited).
    pub fn submit_frame(
        &self,
        elapsed: Duration,
        load: FrameLoad,
    ) -> Result<Option<wgpu::SubmissionIndex>, GpuFailure> {
        if let (Some(renderer), Some(light_view)) = (&self.route, &self.light_view) {
            let light = matches!(load, FrameLoad::Light | FrameLoad::LightChecked);
            let (size, view) = if light {
                (1, light_view)
            } else {
                (0, &self.target_view)
            };
            let mut encoder = self.device.create_command_encoder(&Default::default());
            renderer
                .encode(
                    &mut encoder,
                    size,
                    view,
                    route_frame(elapsed),
                    if let FrameLoad::Scored(i) = load {
                        i
                    } else {
                        0
                    },
                )
                .map_err(|e| GpuFailure::Error(e.into()))?;
            self.light_latest.store(light, Ordering::Relaxed);
            return Ok(self.finish_frame(encoder, load));
        }
        let time_s = elapsed.as_secs_f32();
        let steps = match load {
            FrameLoad::Heavy | FrameLoad::Scored(_) => HEAVY_STEPS,
            FrameLoad::Paced { steps } => steps.clamp(1, HEAVY_STEPS),
            FrameLoad::Light | FrameLoad::LightChecked => LIGHT_STEPS,
        };
        let params: Vec<u8> = [time_s.to_bits(), steps, self.seed_f.to_bits(), 0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        self.queue.write_buffer(&self.params, 0, &params);
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.target_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.render_pipeline);
            pass.set_bind_group(0, &self.render_bind, &[]);
            pass.draw(0..3, 0..1);
        }
        Ok(self.finish_frame(encoder, load))
    }

    /// Keep the calculation check and memory traffic in the same submission
    /// as the scene, regardless of which renderer recorded it.
    fn finish_frame(
        &self,
        mut encoder: wgpu::CommandEncoder,
        load: FrameLoad,
    ) -> Option<wgpu::SubmissionIndex> {
        let check_count = match load {
            FrameLoad::Heavy | FrameLoad::Scored(_) => CHECK_COUNT,
            FrameLoad::LightChecked | FrameLoad::Paced { .. } => LIGHT_CHECK_COUNT,
            FrameLoad::Light => 0,
        };
        if check_count > 0 {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("check"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.check_pipeline);
            pass.set_bind_group(0, &self.check_bind, &[]);
            pass.dispatch_workgroups(check_count.div_ceil(256), 1, 1);
        }
        let copies = match load {
            FrameLoad::Scored(2) => 6,
            FrameLoad::Scored(4) => 3,
            FrameLoad::Heavy | FrameLoad::Scored(_) | FrameLoad::Paced { .. } => 1,
            _ => 0,
        };
        for _ in 0..copies {
            encoder.copy_buffer_to_buffer(&self.copy_src, 0, &self.copy_dst, 0, COPY_BYTES);
        }
        self.queue.submit([encoder.finish()])
    }

    /// One frame of the memory bandwidth load. The first call allocates and fills its buffers.
    pub fn submit_bandwidth(&self) -> Option<wgpu::SubmissionIndex> {
        let load = self.bandwidth.get_or_init(|| {
            crate::bandwidth::Bandwidth::new(&self.device, &self.queue, &self.errors)
        });
        load.submit_frame(&self.queue, &self.device)
    }

    #[cfg(test)]
    pub fn corrupt_bandwidth(&self) {
        if let Some(load) = self.bandwidth.get() {
            load.corrupt(&self.queue);
        }
    }

    /// Mismatches in the bandwidth load's data, counted with the calculation check's.
    pub fn read_bandwidth_errors(&self) -> Result<u32, GpuFailure> {
        if let Some(load) = self.bandwidth.get() {
            load.submit_check(&self.queue, &self.device);
        }
        self.read_errors()
    }

    /// Blocks until `index` has completed (or the GPU stops responding).
    pub fn wait(&self, index: Option<wgpu::SubmissionIndex>) -> Result<(), GpuFailure> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: index,
                timeout: Some(FRAME_TIMEOUT),
            })
            .map(|_| ())
            .map_err(|e| {
                self.health().err().unwrap_or_else(|| match e {
                    wgpu::PollError::Timeout => GpuFailure::Stalled(format!(
                        "The GPU stopped responding for {} s.",
                        FRAME_TIMEOUT.as_secs()
                    )),
                    e => GpuFailure::Error(format!("The GPU stopped responding: {e}")),
                })
            })?;
        self.health()
    }

    /// Clears the mismatch counter (start of a phase).
    pub fn reset_errors(&self) {
        self.queue
            .write_buffer(&self.errors, 0, &0u32.to_le_bytes());
    }

    /// Reads the mismatch counter (end of a phase).
    pub fn read_errors(&self) -> Result<u32, GpuFailure> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("errors"),
            });
        encoder.copy_buffer_to_buffer(&self.errors, 0, &self.errors_readback, 0, 4);
        let index = self.queue.submit([encoder.finish()]);
        let slice = self.errors_readback.slice(..);
        let mapped = Arc::new(Mutex::new(None));
        let mapped_cb = Arc::clone(&mapped);
        slice.map_async(wgpu::MapMode::Read, move |r| {
            if let Ok(mut g) = mapped_cb.lock() {
                *g = Some(r.is_ok());
            }
        });
        self.wait(index)?;
        let ok = mapped.lock().ok().and_then(|g| *g);
        if ok != Some(true) {
            return Err(GpuFailure::Error(
                "Couldn't read the check result from the GPU.".into(),
            ));
        }
        let value = {
            let view = slice.get_mapped_range().map_err(|e| {
                GpuFailure::Error(format!("Couldn't read the check result from the GPU: {e}"))
            })?;
            let mut b = [0u8; 4];
            b.copy_from_slice(&view[..4]);
            u32::from_le_bytes(b)
        };
        self.errors_readback.unmap();
        Ok(value)
    }
}

/// The baked timeline advances at 60 Hz regardless of rendering throughput.
pub fn route_frame(elapsed: Duration) -> usize {
    ((elapsed.as_nanos() * crate::cold_current::FPS as u128 / 1_000_000_000)
        % crate::cold_current::FRAMES as u128) as usize
        + 1
}

fn full_size() -> wgpu::Extent3d {
    light_size(1)
}

/// The full size divided by `divisor` in each direction.
fn light_size(divisor: u32) -> wgpu::Extent3d {
    let divisor = divisor.max(1);
    wgpu::Extent3d {
        width: (TARGET_WIDTH / divisor).max(1),
        height: (TARGET_HEIGHT / divisor).max(1),
        depth_or_array_layers: 1,
    }
}

/// A picture the scene renders into and the window samples.
fn picture(device: &wgpu::Device, label: &str, size: wgpu::Extent3d) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}
