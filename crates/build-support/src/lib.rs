//! Build-script helper shared by every shipped Millivolt executable.
//!
//! [`embed_version_resource`] writes a Windows `VERSIONINFO` resource (product name, product and
//! file version from the workspace version, file description, original file name, copyright)
//! into `OUT_DIR` and links it into the package's binaries. Code signing requires these on every
//! signed file, and Windows shows them in the file's Properties → Details tab.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Shown as "Product name" on every executable.
pub const PRODUCT_NAME: &str = "Millivolt";
/// Same holder as `LICENSE`.
pub const LEGAL_COPYRIGHT: &str = "Copyright (c) 2026 Gimbuhh";

/// What one executable's version resource says about itself.
pub struct VersionResource<'a> {
    /// "File description", e.g. "Millivolt hardware service".
    pub description: &'a str,
    /// The file name the binary ships as, e.g. "millivolt-hw-service.exe".
    pub original_filename: &'a str,
    /// Optional icon (resource ID 1), relative to the package's `Cargo.toml`.
    pub icon: Option<&'a str>,
}

/// Generate the resource script for `res` and link it into this package's binaries.
///
/// Call from `build.rs`. Panics (failing the build) if the version can't be read or the
/// resource compiler fails, so a release can never ship without the resource.
pub fn embed_version_resource(res: &VersionResource<'_>) {
    let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION is set by Cargo");
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"));
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set by Cargo"));

    // Without this Cargo would rerun the script (and the resource compiler) on every source edit.
    println!("cargo:rerun-if-changed=build.rs");
    let icon = res.icon.map(|rel| {
        println!("cargo:rerun-if-changed={rel}");
        manifest_dir.join(rel)
    });
    let script = render_rc(res, &version, icon.as_deref())
        .unwrap_or_else(|e| panic!("could not build the version resource: {e}"));
    let rc_path = out_dir.join("millivolt-version.rc");
    std::fs::write(&rc_path, script)
        .unwrap_or_else(|e| panic!("could not write {}: {e}", rc_path.display()));
    embed_resource::compile(&rc_path, embed_resource::NONE)
        .manifest_optional()
        .unwrap_or_else(|e| panic!("embedding the version resource failed: {e}"));
}

/// The four numeric parts of a `MAJOR.MINOR.PATCH[-pre][+build]` version (the last is 0).
fn numeric_version(version: &str) -> Result<[u16; 4], String> {
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return Err(format!("version {version:?} is not MAJOR.MINOR.PATCH"));
    }
    let mut out = [0u16; 4];
    for (slot, part) in out.iter_mut().zip(parts) {
        *slot = part
            .parse()
            .map_err(|_| format!("version {version:?} has a non-numeric part {part:?}"))?;
    }
    Ok(out)
}

/// Quote a value for an RC string literal (`"` is doubled; backslashes are escapes in RC).
fn rc_string(value: &str) -> String {
    let mut s = String::with_capacity(value.len() + 2);
    s.push('"');
    for ch in value.chars() {
        match ch {
            '"' => s.push_str("\"\""),
            '\\' => s.push_str("\\\\"),
            c => s.push(c),
        }
    }
    s.push('"');
    s
}

fn render_rc(
    res: &VersionResource<'_>,
    version: &str,
    icon: Option<&Path>,
) -> Result<String, String> {
    let [a, b, c, d] = numeric_version(version)?;
    let dotted = format!("{a}.{b}.{c}.{d}");
    let mut rc = String::new();
    let w = |e: std::fmt::Error| e.to_string();
    if let Some(icon) = icon {
        // Forward slashes: rc.exe accepts them, and they need no escaping.
        let path = icon.to_string_lossy().replace('\\', "/");
        writeln!(rc, "1 ICON {}", rc_string(&path)).map_err(w)?;
    }
    let strings = [
        ("FileDescription", res.description),
        ("FileVersion", &dotted),
        (
            "InternalName",
            res.original_filename.trim_end_matches(".exe"),
        ),
        ("LegalCopyright", LEGAL_COPYRIGHT),
        ("OriginalFilename", res.original_filename),
        ("ProductName", PRODUCT_NAME),
        ("ProductVersion", version),
    ];
    writeln!(rc, "1 VERSIONINFO").map_err(w)?;
    writeln!(rc, "FILEVERSION {a},{b},{c},{d}").map_err(w)?;
    writeln!(rc, "PRODUCTVERSION {a},{b},{c},{d}").map_err(w)?;
    writeln!(rc, "FILEFLAGSMASK 0x3F").map_err(w)?;
    writeln!(rc, "FILEFLAGS 0x0").map_err(w)?;
    writeln!(rc, "FILEOS 0x40004").map_err(w)?; // VOS_NT_WINDOWS32
    writeln!(rc, "FILETYPE 0x1").map_err(w)?; // VFT_APP
    writeln!(rc, "FILESUBTYPE 0x0").map_err(w)?;
    writeln!(rc, "BEGIN").map_err(w)?;
    writeln!(rc, "  BLOCK \"StringFileInfo\"").map_err(w)?;
    writeln!(rc, "  BEGIN").map_err(w)?;
    // 0409 = English (United States), 04B0 = Unicode (code page 1200).
    writeln!(rc, "    BLOCK \"040904B0\"").map_err(w)?;
    writeln!(rc, "    BEGIN").map_err(w)?;
    for (key, value) in strings {
        writeln!(rc, "      VALUE {}, {}", rc_string(key), rc_string(value)).map_err(w)?;
    }
    writeln!(rc, "    END").map_err(w)?;
    writeln!(rc, "  END").map_err(w)?;
    writeln!(rc, "  BLOCK \"VarFileInfo\"").map_err(w)?;
    writeln!(rc, "  BEGIN").map_err(w)?;
    writeln!(rc, "    VALUE \"Translation\", 0x409, 1200").map_err(w)?;
    writeln!(rc, "  END").map_err(w)?;
    writeln!(rc, "END").map_err(w)?;
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_version_pads_and_drops_pre_release() {
        assert_eq!(numeric_version("1.0.1").unwrap(), [1, 0, 1, 0]);
        assert_eq!(numeric_version("2.10.3-rc.1+abc").unwrap(), [2, 10, 3, 0]);
        assert!(numeric_version("1.0").is_err());
        assert!(numeric_version("1.x.0").is_err());
    }

    #[test]
    fn rc_strings_escape_quotes_and_backslashes() {
        assert_eq!(rc_string(r#"a "b" c\d"#), r#""a ""b"" c\\d""#);
    }

    #[test]
    fn script_carries_product_version_and_icon() {
        let res = VersionResource {
            description: "Millivolt hardware service",
            original_filename: "millivolt-hw-service.exe",
            icon: None,
        };
        let rc = render_rc(&res, "1.0.1", Some(Path::new(r"C:\x\icon.ico"))).unwrap();
        assert!(rc.starts_with("1 ICON \"C:/x/icon.ico\"\n"));
        assert!(rc.contains("FILEVERSION 1,0,1,0\n"));
        assert!(rc.contains("VALUE \"ProductName\", \"Millivolt\""));
        assert!(rc.contains("VALUE \"ProductVersion\", \"1.0.1\""));
        assert!(rc.contains("VALUE \"FileVersion\", \"1.0.1.0\""));
        assert!(rc.contains("VALUE \"OriginalFilename\", \"millivolt-hw-service.exe\""));
        assert!(rc.contains("VALUE \"InternalName\", \"millivolt-hw-service\""));
        assert!(rc.contains("VALUE \"FileDescription\", \"Millivolt hardware service\""));
    }
}
