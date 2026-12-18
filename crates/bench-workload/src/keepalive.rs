//! `--keepalive`: draws a small offscreen picture on the NVIDIA card about 60 times a second, with
//! no window, until Millivolt closes stdin. Auto-tune runs it beside the test workload.
//!
//! On the reference card a failed trial's driver recovery stayed light (one logged error) while
//! another process was submitting GPU work, also with the monitors asleep, and escalated to a full
//! card reset, which sometimes stalled until a Windows restart, when nothing else was drawing
//! (docs/hardware-notes.md, "Driver recovery after a failed trial"). The picture is never shown or
//! read back.

use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::gpu::NVIDIA_VENDOR_ID;

/// One small frame per display refresh at 60 Hz. The work itself is the point, so this is paced.
const FRAME: Duration = Duration::from_millis(16);
/// Wait before making a new device after the last one was lost (a driver reset is recovering).
const RETRY: Duration = Duration::from_secs(1);
const SIZE: u32 = 256;

struct Drawer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    view: wgpu::TextureView,
    lost: Arc<AtomicBool>,
}

impl Drawer {
    fn new(instance: &wgpu::Instance) -> Option<Self> {
        let adapter = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::DX12))
            .into_iter()
            .find(|a| a.get_info().vendor == NVIDIA_VENDOR_ID)?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("millivolt-keepalive"),
            ..Default::default()
        }))
        .ok()?;
        let lost = Arc::new(AtomicBool::new(false));
        let on_lost = Arc::clone(&lost);
        device.set_device_lost_callback(move |_, _| on_lost.store(true, Ordering::SeqCst));
        // Errors after a reset end this device, not the process.
        let on_error = Arc::clone(&lost);
        device.on_uncaptured_error(Arc::new(move |_: wgpu::Error| {
            on_error.store(true, Ordering::SeqCst)
        }));
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("millivolt-keepalive"),
                size: wgpu::Extent3d {
                    width: SIZE,
                    height: SIZE,
                    depth_or_array_layers: 1,
                },
                format: wgpu::TextureFormat::Rgba8Unorm,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                view_formats: &[],
                texture_binding_view_dimension: None,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            })
            .create_view(&Default::default());
        Some(Self {
            device,
            queue,
            view,
            lost,
        })
    }

    /// Clears the picture once and waits for it. `false` once the device is gone.
    fn draw(&self, shade: f64) -> bool {
        let mut encoder = self.device.create_command_encoder(&Default::default());
        drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: shade,
                        g: 0.0,
                        b: 0.0,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        }));
        let index = self.queue.submit([encoder.finish()]);
        let waited = self.device.poll(wgpu::PollType::Wait {
            submission_index: index,
            timeout: Some(Duration::from_secs(2)),
        });
        waited.is_ok() && !self.lost.load(Ordering::SeqCst)
    }
}

pub fn run() -> Result<(), i32> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_reader = Arc::clone(&stop);
    // Millivolt closes stdin (or exits) to end the keepalive.
    std::thread::spawn(move || {
        let mut sink = [0u8; 64];
        let mut stdin = std::io::stdin().lock();
        while matches!(stdin.read(&mut sink), Ok(n) if n > 0) {}
        stop_reader.store(true, Ordering::SeqCst);
    });
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    let instance = wgpu::Instance::new(desc);
    let mut drawer: Option<Drawer> = None;
    let mut frame = 0u64;
    while !stop.load(Ordering::SeqCst) {
        if drawer.is_none() {
            drawer = Drawer::new(&instance);
        }
        let Some(d) = drawer.as_ref() else {
            std::thread::sleep(RETRY);
            continue;
        };
        frame += 1;
        if !d.draw((frame % 60) as f64 / 600.0) {
            drawer = None;
            std::thread::sleep(RETRY);
            continue;
        }
        std::thread::sleep(FRAME);
    }
    Ok(())
}
