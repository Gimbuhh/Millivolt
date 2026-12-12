//! Embeds the Windows version resource (product name, version, description) and the
//! application icon as resource ID 1, which is where GPUI loads the window and taskbar icon
//! from (`gpui_platform_windows` `load_icon`). GPUI's own build script already embeds the
//! PerMonitorV2 / Common Controls v6 manifest.

fn main() {
    millivolt_build_support::embed_version_resource(&millivolt_build_support::VersionResource {
        description: "Millivolt",
        original_filename: "millivolt.exe",
        icon: Some("icons/icon.ico"),
    });
}
