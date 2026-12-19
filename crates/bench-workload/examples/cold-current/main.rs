//! Offline frame inspection on the DX12 software adapter. No tuning or scoring.
#[path = "../../src/cold_current/mod.rs"]
mod cold_current;
#[path = "../../src/software_adapter.rs"]
mod software_adapter;
use cold_current::{FRAMES, Renderer, Scene, load};
use software_adapter::software_adapter;
use std::{fs::File, io::BufWriter, time::Duration};
use wgpu as w;

const PREVIEW: w::Extent3d = w::Extent3d {
    width: 1280,
    height: 720,
    depth_or_array_layers: 1,
};
const COLOR: w::TextureFormat = w::TextureFormat::Rgba8UnormSrgb;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn main() -> Result<()> {
    let mut frames = Vec::new();
    let mut raw = false;
    let mut size = PREVIEW;
    let mut batch = 1;
    for arg in std::env::args().skip(1) {
        if arg == "--1440p" {
            size.width = 2560;
            size.height = 1440;
        } else if arg == "--batch" {
            batch = 4;
        } else if arg == "--rgba" {
            raw = true;
        } else if arg == "--sequence" {
            frames.extend(1..=FRAMES);
        } else {
            frames.push(arg.parse::<usize>()?);
        }
    }
    if frames.is_empty() {
        frames.extend([1, 279, 492, 493, 709, 939]);
    }
    let data = load(File::open("target/cold-current/passage.ccz")?)?;
    let scene = Scene::decode(&data).ok_or("Invalid Cold Current bake")?;
    let adapter = software_adapter().ok_or("No software DX12 adapter")?;
    eprintln!("{}", adapter.get_info().name);
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let renderer = Renderer::new(&device, scene, &[size], COLOR);
    drop(data);
    let target = device.create_texture(&w::TextureDescriptor {
        label: Some("Preview"),
        size,
        format: COLOR,
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D2,
        view_formats: &[],
        texture_binding_view_dimension: None,
        usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
    });
    let output = target.create_view(&Default::default());
    let frame_bytes = u64::from(size.width * size.height * 4);
    let readback = device.create_buffer(&w::BufferDescriptor {
        label: None,
        size: frame_bytes * batch as u64,
        usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    for group in frames.chunks(batch) {
        let mut encoder = device.create_command_encoder(&Default::default());
        for (index, &f) in group.iter().enumerate() {
            renderer.encode(&mut encoder, 0, &output, f, 0)?;
            encoder.copy_texture_to_buffer(
                target.as_image_copy(),
                w::TexelCopyBufferInfo {
                    buffer: &readback,
                    layout: w::TexelCopyBufferLayout {
                        offset: index as u64 * frame_bytes,
                        bytes_per_row: Some(size.width * 4),
                        rows_per_image: None,
                    },
                },
                size,
            );
        }
        let submission = queue.submit([encoder.finish()]);
        let slice = readback.slice(..group.len() as u64 * frame_bytes);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(w::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device.poll(w::PollType::Wait {
            submission_index: submission,
            timeout: Some(Duration::from_secs(30)),
        })?;
        rx.recv()??;
        if raw {
            use std::io::Write;
            std::io::stdout()
                .lock()
                .write_all(&slice.get_mapped_range()?)?;
            readback.unmap();
            continue;
        }
        {
            let pixels = slice.get_mapped_range()?;
            for (f, image) in group.iter().zip(pixels.chunks_exact(frame_bytes as usize)) {
                let path = format!("target/cold-current/wgpu-{f:03}.png");
                let mut png = png::Encoder::new(
                    BufWriter::new(File::create(&path)?),
                    size.width,
                    size.height,
                );
                png.set_color(png::ColorType::Rgba);
                png.set_compression(png::Compression::Fast);
                let mut writer = png.write_header()?;
                writer.write_image_data(image)?;
                writer.finish()?;
                println!("{path}");
            }
        }
        readback.unmap();
    }
    Ok(())
}
