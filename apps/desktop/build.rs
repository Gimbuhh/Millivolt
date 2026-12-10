//! Embeds the application icon as resource ID 1, which is where GPUI loads the window and
//! taskbar icon from (`gpui_platform_windows` `load_icon`). GPUI's own build script already
//! embeds the PerMonitorV2 / Common Controls v6 manifest.

fn main() {
    println!("cargo:rerun-if-changed=millivolt.rc");
    println!("cargo:rerun-if-changed=icons/icon.ico");
    embed_resource::compile("millivolt.rc", embed_resource::NONE)
        .manifest_optional()
        .unwrap_or_else(|err| panic!("embedding the Millivolt icon resource failed: {err}"));
}
