/// Tests that load the software adapter hold this, so they take turns. Microsoft's software
/// renderer (`d3d10warp.dll`) crashed with an access violation in about one in three runs when
/// `route_check::software_route` and the window test rendered at the same time in one process
/// (2026-12-12, version 10.0.26100.10068).
#[cfg(test)]
pub static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn software_adapter() -> Option<wgpu::Adapter> {
    software_instance().map(|(_, adapter)| adapter)
}

/// The DX12 software adapter with its instance (for window surfaces).
pub fn software_instance() -> Option<(wgpu::Instance, wgpu::Adapter)> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    desc.backend_options.dx12.shader_compiler = wgpu::Dx12Compiler::Fxc;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::DX12))
        .into_iter()
        .find(|a| a.get_info().device_type == wgpu::DeviceType::Cpu)?;
    Some((instance, adapter))
}
