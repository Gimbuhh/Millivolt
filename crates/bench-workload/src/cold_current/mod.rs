//! Cold Current assets and rendering. No service access.
mod renderer;
mod scene;

pub use renderer::Renderer;
pub use scene::{FRAMES, Scene};
pub const FPS: usize = 60;
use std::io::{self, Read};

pub fn load(source: impl Read) -> io::Result<Vec<u8>> {
    const LIMIT: u64 = 64 * 1024 * 1024;
    // The bundled route expands to just under 12 MiB. Keep the hard cap below.
    let mut data = Vec::with_capacity(12 * 1024 * 1024);
    flate2::read::ZlibDecoder::new(source)
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Bake exceeds 64 MiB",
        ));
    }
    Ok(data)
}
