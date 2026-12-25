// TODO: in this file:
// - Remove all calls to `Default::default()`. Instead, manually set them, and link to the spec stating what defaults should be used.
// - Implement all todos.
// - Remove all unwraps.
// - Remove clippy allows, and either fix the code, or add comments explaining why it's okay to leave it.

#![allow(clippy::unwrap_or_default)]
#![allow(clippy::new_without_default)]

use std::sync::Arc;

use wasmtime::component::HasData;

// ToCore trait used for resources, records, and variants.
// Into trait used for enums and flags, since they never need table access.
mod enum_conversions;
mod flags_conversions;
mod to_core_conversions;

mod error;
mod trait_impls;
mod types;
pub use types::*;

mod poll;
#[cfg(feature = "tokio")]
pub use poll::spawn_poll_devices_tokio_thread;
pub use poll::{
    poll_devices_loop, spawn_poll_devices_thread, MpscPollNotifier, PollDevicesConfig,
    PollDevicesRequest, PollNotifier,
};

/// Re-export of `wgpu_core` and `wgpu_types` so that runtime implementors don't need to keep track of what version of wgpu this crate is using.
pub mod reexports {
    pub use wgpu_core;
    pub use wgpu_types;
}

// https://searchfox.org/mozilla-central/source/dom/webgpu/Instance.h#68
#[cfg(target_os = "android")]
const PREFERRED_CANVAS_FORMAT: wasi::webgpu::webgpu::GpuTextureFormat =
    wasi::webgpu::webgpu::GpuTextureFormat::Rgba8unorm;
#[cfg(not(target_os = "android"))]
const PREFERRED_CANVAS_FORMAT: wasi::webgpu::webgpu::GpuTextureFormat =
    wasi::webgpu::webgpu::GpuTextureFormat::Bgra8unorm;

#[cfg(all(
    not(target_os = "linux"),
    not(target_os = "android"),
    not(target_os = "windows"),
    not(target_os = "macos"),
    not(target_os = "ios"),
))]
pub(crate) type Backend = wgpu_core::api::Gl;

wasmtime::component::bindgen!({
    world: "wasi:webgpu/imports",
    imports: {
        "wasi:webgpu/webgpu.[method]gpu-device.lost": store | trappable,
        "wasi:webgpu/webgpu.[method]gpu-device.on-uncaptured-error": store | trappable,
        default: trappable,
    },
    with: {
        "wasi:webgpu/webgpu.gpu-adapter": types::Adapter,
        "wasi:webgpu/webgpu.gpu-device": types::Device,
        "wasi:webgpu/webgpu.gpu-queue": types::Queue,
        "wasi:webgpu/webgpu.gpu-command-encoder": types::CommandEncoder,
        "wasi:webgpu/webgpu.gpu-render-pass-encoder": wgpu_core::command::RenderPass,
        "wasi:webgpu/webgpu.gpu-compute-pass-encoder": wgpu_core::command::ComputePass,
        "wasi:webgpu/webgpu.gpu-shader-module": types::ShaderModule,
        "wasi:webgpu/webgpu.gpu-render-pipeline": types::RenderPipeline,
        "wasi:webgpu/webgpu.gpu-render-bundle-encoder": wgpu_core::command::RenderBundleEncoder,
        "wasi:webgpu/webgpu.gpu-render-bundle": types::RenderBundle,
        "wasi:webgpu/webgpu.gpu-command-buffer": types::CommandBuffer,
        "wasi:webgpu/webgpu.gpu-buffer": types::Buffer,
        "wasi:webgpu/webgpu.gpu-pipeline-layout": types::PipelineLayout,
        "wasi:webgpu/webgpu.gpu-bind-group-layout": types::BindGroupLayout,
        "wasi:webgpu/webgpu.gpu-sampler": types::Sampler,
        "wasi:webgpu/webgpu.gpu-supported-features": wgpu_types::Features,
        "wasi:webgpu/webgpu.gpu-texture": types::Texture,
        "wasi:webgpu/webgpu.gpu-compute-pipeline": types::ComputePipeline,
        "wasi:webgpu/webgpu.gpu-bind-group": types::BindGroup,
        "wasi:webgpu/webgpu.gpu-texture-view": types::TextureView,
        "wasi:webgpu/webgpu.gpu-adapter-info": wgpu_types::AdapterInfo,
        "wasi:webgpu/webgpu.gpu-query-set": types::QuerySet,
        "wasi:webgpu/webgpu.gpu-supported-limits": wgpu_types::Limits,
        "wasi:webgpu/webgpu.gpu-error": types::GpuError,
        "wasi:webgpu/webgpu.gpu-device-lost-info": types::DeviceLostInfo,
        "wasi:webgpu/webgpu.gpu-compilation-info": types::CompilationInfo,
        "wasi:webgpu/webgpu.gpu-compilation-message": types::CompilationMessage,
        "wasi:webgpu/webgpu.wgsl-language-features": types::WgslLanguageFeatures,
        "wasi:webgpu/webgpu.record-gpu-pipeline-constant-value": types::RecordGpuPipelineConstantValue,
        "wasi:webgpu/webgpu.record-option-gpu-size64": types::RecordOptionGpuSize64,
    },
});

// linker connection
pub fn add_to_linker<T>(l: &mut wasmtime::component::Linker<T>) -> wasmtime::Result<()>
where
    T: WasiWebGpuCtxView,
{
    wasi::webgpu::webgpu::add_to_linker::<_, HasWasiWebGpuCtx>(l, T::webgpu_ctx)?;
    Ok(())
}

/// returns a struct of references.
/// Returning all references in a struct allows us to use different mutable references at the same time.
pub trait WasiWebGpuCtxView: Send {
    /// Return a [WasiWebGpu] from mutable reference to self.
    fn webgpu_ctx(&mut self) -> WasiWebGpuCtx<'_>;
}

pub struct WasiWebGpuCtx<'a> {
    /// A wgpu-core Instance created with [`wgpu_types::InstanceFlags::STRICT_WEBGPU_COMPLIANCE`]
    pub instance: &'a Arc<wgpu_core::instance::Instance>,
    /// Notified each time the instance needs polling.
    pub poll_notifier: &'a dyn PollNotifier,
    pub table: &'a mut wasmtime::component::ResourceTable,
    pub options: &'a WasiWebGpuOptions,
}

impl WasiWebGpuCtx<'_> {
    /// Tells the embedder the instance needs polling.
    pub(crate) fn request_poll(&self) {
        self.poll_notifier.notify(PollDevicesRequest(()));
    }
}

/// Extra WebGPU options
#[derive(Clone, Debug, Default)]
pub struct WasiWebGpuOptions {
    /// Memory allocation strategy passed to wgpu on every `request-device`.
    pub device_memory_hints: wgpu_types::MemoryHints,
    /// Passed to wgpu on every `request-adapter`. When true, adapter limits are
    /// rounded down to standard buckets, which reduces fingerprinting by guests.
    /// See https://docs.rs/wgpu-core/latest/wgpu_core/limits/index.html#limit-bucketing.
    pub apply_limit_buckets: bool,
}

struct HasWasiWebGpuCtx;

impl HasData for HasWasiWebGpuCtx {
    type Data<'a> = WasiWebGpuCtx<'a>;
}
