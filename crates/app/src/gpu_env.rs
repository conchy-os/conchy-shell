//! Vulkan software-rendering (Lavapipe) detection and GPU error reporting.

use std::sync::atomic::{AtomicBool, Ordering};

use gpui::WindowBackgroundAppearance;

static GPU_ERROR_REPORTED: AtomicBool = AtomicBool::new(false);

/// Returns `true` when GPUI/wgpu is expected to run on CPU software Vulkan (`lavapipe`).
pub fn is_software_vulkan() -> bool {
    conchy_config::gpu::is_software_vulkan_expected()
}

/// Chooses opaque shell surfaces under software rendering to cut compositor blend cost.
pub fn window_background_appearance() -> WindowBackgroundAppearance {
    if is_software_vulkan() {
        WindowBackgroundAppearance::Opaque
    } else {
        WindowBackgroundAppearance::Transparent
    }
}

/// Logs once at daemon startup if Conchy Shell is running on software Vulkan.
pub fn log_startup_mode() {
    if is_software_vulkan() {
        tracing::warn!(
            "Software Vulkan (Lavapipe) detected; using opaque shell surfaces for responsiveness"
        );
    }
}

/// Reports an actionable GPU/Vulkan window creation error once per process.
pub fn report_gpu_open_failure(context: &str, err: &dyn std::fmt::Display) {
    if GPU_ERROR_REPORTED.swap(true, Ordering::SeqCst) {
        return;
    }
    let msg = conchy_config::gpu::notify_gpu_init_failure("conchy-shell", context, err);
    tracing::error!("{msg}");
}
