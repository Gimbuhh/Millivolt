//! Embeds the Windows version resource (product name, version, description).

fn main() {
    millivolt_build_support::embed_version_resource(&millivolt_build_support::VersionResource {
        description: "Millivolt benchmark workload",
        original_filename: "millivolt-bench.exe",
        icon: None,
    });
}
