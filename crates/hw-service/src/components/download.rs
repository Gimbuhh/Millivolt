//! Allowlisted HTTPS downloads with streaming SHA-256 (AGENTS.md §7.B).
//!
//! Every hop (the manifest URL and each redirect `Location`) is validated against
//! [`millivolt_shared::ALLOWED_DOWNLOAD_HOSTS`] before it is requested. Bodies are capped, hashed
//! while streaming, and only renamed into place after the size and SHA-256 both match.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use millivolt_shared::{MAX_REDIRECTS, validate_download_url};
use sha2::{Digest, Sha256};

use super::deps::HttpFetcher;

/// Split a validated `https://host/path?query` into `(host, path_and_query)`.
fn split_url(url: &str) -> Result<(String, String), String> {
    let host = validate_download_url(url).map_err(|e| e.to_string())?;
    let rest = &url["https://".len()..];
    let idx = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let mut path = rest[idx..].to_string();
    if let Some(hash) = path.find('#') {
        path.truncate(hash);
    }
    Ok((host, path))
}

const HTTP_STATUS_PREFIX: &str = "HTTP ";

/// Whether a download error from this module is a plain HTTP 404 (the resource does not exist).
pub fn is_not_found(err: &str) -> bool {
    err.strip_prefix(HTTP_STATUS_PREFIX)
        .is_some_and(|rest| rest.starts_with("404 "))
}

/// GET `url`, following at most [`MAX_REDIRECTS`] allowlisted redirects, streaming the final
/// 2xx body into `sink`. Returns the number of bytes written.
pub fn fetch_following_allowlisted_redirects(
    http: &dyn HttpFetcher,
    url: &str,
    max_bytes: u64,
    sink: &mut dyn Write,
    progress: &mut dyn FnMut(u64),
) -> Result<u64, String> {
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let (host, path) = split_url(&current)?;
        let mut written = 0u64;
        let mut counting = |n: u64| {
            written = n;
            progress(n);
        };
        let resp = http.get(&host, &path, max_bytes, sink, &mut counting)?;
        match resp.status {
            200..=299 => return Ok(written),
            300..=399 => {
                let location = resp
                    .location
                    .ok_or_else(|| format!("HTTP {} from {host} without Location", resp.status))?;
                // Relative redirects are not used by GitHub; refusing them keeps one code path.
                validate_download_url(&location)
                    .map_err(|e| format!("redirect from {host} refused: {e}"))?;
                current = location;
            }
            status => return Err(format!("{}{status} from {host}", HTTP_STATUS_PREFIX)),
        }
    }
    Err(format!("too many redirects (more than {MAX_REDIRECTS})"))
}

/// Writer adapter that hashes everything it forwards.
struct HashingWriter<W: Write> {
    inner: W,
    hasher: Sha256,
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hasher.update(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

pub fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Download `url` to `dest` (via `dest.part`), requiring exactly `expected_size` bytes and
/// `expected_sha256`. On any failure the partial file is deleted and `dest` is untouched.
pub fn download_verified(
    http: &dyn HttpFetcher,
    url: &str,
    dest: &Path,
    expected_size: u64,
    expected_sha256: &str,
    progress: &mut dyn FnMut(u64),
) -> Result<(), String> {
    let part = dest.with_extension(format!(
        "{}.part",
        dest.extension().and_then(|e| e.to_str()).unwrap_or("bin")
    ));
    let result = (|| {
        let file = File::create(&part).map_err(|e| format!("create {}: {e}", part.display()))?;
        let mut writer = HashingWriter {
            inner: BufWriter::new(file),
            hasher: Sha256::new(),
        };
        let written =
            fetch_following_allowlisted_redirects(http, url, expected_size, &mut writer, progress)?;
        writer.flush().map_err(|e| e.to_string())?;
        let HashingWriter { inner, hasher } = writer;
        drop(inner.into_inner().map_err(|e| e.to_string())?);
        if written != expected_size {
            return Err(format!(
                "size mismatch: expected {expected_size} bytes, downloaded {written}"
            ));
        }
        let actual = hex(&hasher.finalize());
        if actual != expected_sha256 {
            return Err(format!(
                "SHA-256 mismatch: expected {expected_sha256}, got {actual}"
            ));
        }
        std::fs::rename(&part, dest).map_err(|e| format!("rename into {}: {e}", dest.display()))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Download a small document (manifest, signature) into memory.
pub fn download_to_memory(
    http: &dyn HttpFetcher,
    url: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    fetch_following_allowlisted_redirects(http, url, max_bytes, &mut buf, &mut |_| {})?;
    if buf.len() as u64 > max_bytes {
        return Err(format!("response exceeds {max_bytes} bytes"));
    }
    Ok(buf)
}

/// SHA-256 of a file on disk (lowercase hex).
pub fn sha256_file(path: &Path) -> Result<String, String> {
    millivolt_tuner::verify::sha256_file_hex(path)
        .map_err(|e| format!("hash {}: {e}", path.display()))
}
