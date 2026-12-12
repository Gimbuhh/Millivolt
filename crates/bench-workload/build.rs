//! Embeds the Windows version resource (product name, version, description) and the app icon,
//! which the Cold Current window shows.

fn main() {
    millivolt_build_support::embed_version_resource(&millivolt_build_support::VersionResource {
        description: "Millivolt benchmark workload",
        original_filename: "millivolt-bench.exe",
        icon: Some("../../apps/desktop/icons/icon.ico"),
    });
}
