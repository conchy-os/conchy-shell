# GPUI WGPU backend for Conchy Shell

Source from zed-industries/zed, crates/gpui_wgpu at 347f171a3fd00a3b672382d78348b37bd969d17c (Apache-2.0).
The standalone manifest resolves the upstream workspace dependencies.
Conchy changes in wgpu_context.rs and wgpu_renderer.rs share immutable pipelines
and layouts between windows on the same GPU device. Surface and frame state
remain per window. Rebase this patch when updating the GPUI revision.
