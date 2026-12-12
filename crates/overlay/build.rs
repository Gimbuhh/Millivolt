//! Embeds the Windows version resource (product name, version, description).

fn main() {
    millivolt_build_support::embed_version_resource(&millivolt_build_support::VersionResource {
        description: "Millivolt overlay",
        original_filename: "millivolt-overlay.exe",
        icon: None,
    });
}
