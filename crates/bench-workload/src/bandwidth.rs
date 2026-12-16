//! The memory bandwidth load of Auto-tune's memory trials. Cold Current's frame rate does not
//! follow the memory clock (offsets from +500 to +3000 MHz left it unchanged on the reference
//! card, 2026-12-12), so memory trials measure copies between two buffers far larger than the
//! GPU's caches instead.
//!
//! The data travels back and forth through every copy and is compared with its formula at the
//! end, so a corrupted transfer anywhere shows as a mismatch in the shared error counter.
//! Allocated only when a memory trial asks for it.

use wgpu::util::DeviceExt;

/// Each buffer. Far larger than the L2 cache of any supported card.
pub const BYTES: u64 = 256 * 1024 * 1024;
/// One storage binding (the default limit is 128 MiB).
pub const CHUNK: u64 = 64 * 1024 * 1024;
const CHUNKS: u64 = BYTES / CHUNK;
/// Copies per frame, alternating direction. Even, so the data ends where it started.
const COPIES: u64 = 16;
/// Each copy reads and writes the whole buffer.
pub const BYTES_PER_FRAME: u64 = 2 * BYTES * COPIES;

const SHADER: &str = r#"
struct Chunk { base: u32, pad0: u32, pad1: u32, pad2: u32 };
@group(0) @binding(0) var<storage, read_write> data: array<u32>;
@group(0) @binding(1) var<storage, read_write> errors: atomic<u32>;
@group(0) @binding(2) var<uniform> chunk: Chunk;

fn pattern(i: u32) -> u32 {
    var x = i * 0x9E3779B9u + 0x7F4A7C15u;
    x = x ^ (x >> 16u);
    x = x * 0x7FEB352Du;
    x = x ^ (x >> 15u);
    x = x * 0x846CA68Bu;
    return x ^ (x >> 16u);
}

// Dispatched as 256 × 256 workgroups of 256: one element each, 16 Mi per chunk.
fn element(id: vec3<u32>) -> u32 {
    return id.y * 65536u + id.x;
}

@compute @workgroup_size(256)
fn fill(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = element(id);
    data[i] = pattern(chunk.base + i);
}

@compute @workgroup_size(256)
fn check(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = element(id);
    if (data[i] != pattern(chunk.base + i)) {
        atomicAdd(&errors, 1u);
    }
}
"#;

pub struct Bandwidth {
    a: wgpu::Buffer,
    b: wgpu::Buffer,
    fill: wgpu::ComputePipeline,
    check: wgpu::ComputePipeline,
    fill_binds: Vec<wgpu::BindGroup>,
    check_binds: Vec<wgpu::BindGroup>,
}

impl Bandwidth {
    /// Allocates both buffers and writes the pattern into the first.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, errors: &wgpu::Buffer) -> Self {
        let usage = wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST;
        let buffer = |label| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: BYTES,
                usage,
                mapped_at_creation: false,
            })
        };
        let (a, b) = (buffer("bandwidth-a"), buffer("bandwidth-b"));
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("bandwidth"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let (fill, check) = (pipeline("fill"), pipeline("check"));
        let chunks: Vec<wgpu::Buffer> = (0..CHUNKS)
            .map(|n| {
                let base = (n * CHUNK / 4) as u32;
                let bytes: Vec<u8> = [base, 0, 0, 0]
                    .iter()
                    .flat_map(|v| v.to_le_bytes())
                    .collect();
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("bandwidth-chunk"),
                    contents: &bytes,
                    usage: wgpu::BufferUsages::UNIFORM,
                })
            })
            .collect();
        let binds = |pipeline: &wgpu::ComputePipeline, with_errors: bool| -> Vec<wgpu::BindGroup> {
            (0..CHUNKS as usize)
                .map(|n| {
                    let mut entries = vec![
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &a,
                                offset: n as u64 * CHUNK,
                                size: wgpu::BufferSize::new(CHUNK),
                            }),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: chunks[n].as_entire_binding(),
                        },
                    ];
                    if with_errors {
                        entries.push(wgpu::BindGroupEntry {
                            binding: 1,
                            resource: errors.as_entire_binding(),
                        });
                    }
                    device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("bandwidth"),
                        layout: &pipeline.get_bind_group_layout(0),
                        entries: &entries,
                    })
                })
                .collect()
        };
        let load = Self {
            fill_binds: binds(&fill, false),
            check_binds: binds(&check, true),
            a,
            b,
            fill,
            check,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        load.dispatch(&mut encoder, &load.fill, &load.fill_binds);
        queue.submit([encoder.finish()]);
        load
    }

    fn dispatch(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::ComputePipeline,
        binds: &[wgpu::BindGroup],
    ) {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("bandwidth"),
            timestamp_writes: None,
        });
        pass.set_pipeline(pipeline);
        for bind in binds {
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(256, 256, 1);
        }
    }

    /// One frame: [`COPIES`] whole-buffer copies, there and back.
    pub fn submit_frame(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
    ) -> Option<wgpu::SubmissionIndex> {
        let mut encoder = device.create_command_encoder(&Default::default());
        for n in 0..COPIES {
            let (from, to) = if n % 2 == 0 {
                (&self.a, &self.b)
            } else {
                (&self.b, &self.a)
            };
            encoder.copy_buffer_to_buffer(from, 0, to, 0, BYTES);
        }
        queue.submit([encoder.finish()])
    }

    /// Adds every element that no longer matches its formula to the error counter.
    pub fn submit_check(
        &self,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
    ) -> Option<wgpu::SubmissionIndex> {
        let mut encoder = device.create_command_encoder(&Default::default());
        self.dispatch(&mut encoder, &self.check, &self.check_binds);
        queue.submit([encoder.finish()])
    }
}

#[cfg(test)]
impl Bandwidth {
    /// Flips one bit of the first element, as a failing memory transfer would.
    pub fn corrupt(&self, queue: &wgpu::Queue) {
        queue.write_buffer(&self.a, 0, &1u32.to_le_bytes());
    }
}

/// Median throughput in GB/s from completion-to-completion frame times.
pub fn throughput_gbs(frame_ms: &[f32]) -> Option<f64> {
    let mut frame_ms: Vec<f32> = frame_ms
        .iter()
        .copied()
        .filter(|ms| ms.is_finite() && *ms > 0.0)
        .collect();
    frame_ms.sort_by(f32::total_cmp);
    let median = f64::from(*frame_ms.get(frame_ms.len() / 2)?);
    Some(BYTES_PER_FRAME as f64 / (median / 1_000.0) / 1e9)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throughput_uses_the_median_frame() {
        // 8 GiB per frame in 10 ms is 859 GB/s; outliers don't move it.
        let frames = [10.0, 10.0, 10.0, 0.0, f32::NAN, 500.0, 1.0];
        let gbs = throughput_gbs(&frames).unwrap();
        assert!((gbs - 858.99).abs() < 0.01, "{gbs}");
        assert!(throughput_gbs(&[]).is_none());
    }

    /// Read-only check of the copy throughput at the card's current settings:
    /// `cargo test -p millivolt-bench-workload --release -- --ignored --nocapture nvidia_bandwidth`
    #[test]
    #[ignore = "manual NVIDIA bandwidth reading; about ten seconds of GPU load"]
    fn nvidia_bandwidth() {
        use crate::{check, gpu};
        let seed = millivolt_shared::WORKLOAD_SEED;
        let expected =
            check::check_reference(check::check_seed(seed), gpu::CHECK_COUNT, gpu::CHECK_ROUNDS);
        let gpu = gpu::Gpu::new(seed, &expected).expect("NVIDIA adapter");
        println!("{} ({})", gpu.adapter_name, gpu.backend);
        gpu.reset_errors();
        for round in 0..2 {
            let mut frames = Vec::new();
            let mut last = None;
            let t0 = std::time::Instant::now();
            while t0.elapsed() < std::time::Duration::from_secs(5) {
                gpu.wait(gpu.submit_bandwidth()).unwrap();
                let now = std::time::Instant::now();
                if let Some(prev) = last {
                    frames.push(now.duration_since(prev).as_secs_f32() * 1_000.0);
                }
                last = Some(now);
            }
            let gbs = throughput_gbs(&frames).unwrap();
            println!("round {round}: {gbs:.1} GB/s over {} frames", frames.len());
        }
        assert_eq!(gpu.read_bandwidth_errors().unwrap(), 0);
    }

    #[test]
    #[ignore = "requires the DX12 software adapter"]
    fn software_copies_keep_the_data_and_the_check_finds_a_bad_word() {
        use crate::{check, gpu};
        let _turn = crate::software_adapter::TURN
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let adapter = crate::software_adapter::software_adapter().expect("No software adapter");
        let seed = millivolt_shared::WORKLOAD_SEED;
        let expected =
            check::check_reference(check::check_seed(seed), gpu::CHECK_COUNT, gpu::CHECK_ROUNDS);
        let gpu = gpu::Gpu::from_adapter(&adapter, seed, &expected).unwrap();
        gpu.reset_errors();
        for _ in 0..2 {
            gpu.wait(gpu.submit_bandwidth()).unwrap();
        }
        assert_eq!(gpu.read_bandwidth_errors().unwrap(), 0);
        gpu.corrupt_bandwidth();
        gpu.reset_errors();
        assert_eq!(gpu.read_bandwidth_errors().unwrap(), 1);
    }
}
