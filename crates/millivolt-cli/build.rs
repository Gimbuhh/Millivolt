//! Embeds the Windows version resource (product name, version, description).

fn main() {
    millivolt_build_support::embed_version_resource(&millivolt_build_support::VersionResource {
        description: "Millivolt command-line tool",
        original_filename: "millivolt-cli.exe",
        icon: None,
    });
}
