// Wrappers around `wgpu_*` types
// Every type here should have an explanation as to why we can't use the type directly.

use std::{
    collections::HashMap,
    fmt::Debug,
    sync::{Arc, Mutex},
};

use crate::{error::ErrorHandler, wasi::webgpu::webgpu};

pub struct WgslLanguageFeatures;
impl WgslLanguageFeatures {
    pub fn new() -> Self {
        Self
    }
    pub fn has(&self, feature: &str) -> bool {
        use wgpu_core::naga::front::wgsl::LanguageExtension;
        matches!(
            LanguageExtension::from_ident(feature),
            Some(LanguageExtension::Implemented(_))
        )
    }
}

pub struct CompilationInfo {
    pub(crate) messages: Arc<[CompilationMessage]>,
}

#[derive(Clone, Debug)]
pub struct CompilationMessage {
    pub(crate) message: String,
    pub(crate) message_type: webgpu::GpuCompilationMessageType,
    pub(crate) line_num: u64,
    pub(crate) line_pos: u64,
    pub(crate) offset: u64,
    pub(crate) length: u64,
}

impl From<&wgpu_types::CompilationMessage> for CompilationMessage {
    fn from(message: &wgpu_types::CompilationMessage) -> Self {
        let location = message.location;
        Self {
            message: message.message.clone(),
            message_type: message.message_type.into(),
            line_num: location.map(|l| l.line_number.into()).unwrap_or(0),
            line_pos: location.map(|l| l.line_position.into()).unwrap_or(0),
            offset: location.map(|l| l.offset.into()).unwrap_or(0),
            length: location.map(|l| l.length.into()).unwrap_or(0),
        }
    }
}

// can't pass generics to `wasmtime::component::bindgen`
// TODO: these should be unit-structs instead of `types` so that the internals are private to the crate
pub type RecordGpuPipelineConstantValue = HashMap<String, webgpu::GpuPipelineConstantValue>;
pub type RecordOptionGpuSize64 = HashMap<String, Option<webgpu::GpuSize64>>;

// wgpu-core keeps a buffer's map state private, so it's tracked here.
pub struct Buffer {
    pub(crate) buffer: Arc<wgpu_core::resource::Buffer>,
    pub(crate) label: String,
    pub(crate) map_state: webgpu::GpuBufferMapState,
}

// TODO: this should be unit-structs instead of `type` so that the internals are private to the crate
pub type Adapter = Arc<wgpu_core::instance::Adapter>;

// wgpu-core can't change a label after creation, so every resource with a label keeps its own copy.
pub struct BindGroup {
    pub bind_group: Arc<wgpu_core::binding_model::BindGroup>,
    pub label: String,
}
pub struct BindGroupLayout {
    pub bind_group_layout: Arc<wgpu_core::binding_model::BindGroupLayout>,
    pub label: String,
}
pub struct CommandBuffer {
    pub command_buffer: Arc<wgpu_core::command::CommandBuffer>,
    pub label: String,
}
pub struct PipelineLayout {
    pub pipeline_layout: Arc<wgpu_core::binding_model::PipelineLayout>,
    pub label: String,
}
pub struct RenderBundle {
    pub render_bundle: Arc<wgpu_core::command::RenderBundle>,
    pub label: String,
}
pub struct Sampler {
    pub sampler: Arc<wgpu_core::resource::Sampler>,
    pub label: String,
}
pub struct ShaderModule {
    pub shader_module: Arc<wgpu_core::pipeline::ShaderModule>,
    pub label: String,
}
pub struct Texture {
    pub texture: Arc<wgpu_core::resource::Texture>,
    pub label: String,
}
pub struct TextureView {
    pub texture_view: Arc<wgpu_core::resource::TextureView>,
    pub label: String,
}
pub struct CommandEncoder {
    pub command_encoder: Arc<wgpu_core::command::CommandEncoder>,
    pub label: String,
}
pub struct RenderPipeline {
    pub render_pipeline: Arc<wgpu_core::pipeline::RenderPipeline>,
    pub label: String,
}
pub struct ComputePipeline {
    pub compute_pipeline: Arc<wgpu_core::pipeline::ComputePipeline>,
    pub label: String,
}
pub struct RenderPassEncoder {
    pub render_pass: wgpu_core::command::RenderPass,
    pub label: String,
}
pub struct ComputePassEncoder {
    pub compute_pass: wgpu_core::command::ComputePass,
    pub label: String,
}
pub struct RenderBundleEncoder {
    pub render_bundle_encoder: wgpu_core::command::RenderBundleEncoder,
    pub label: String,
}

#[derive(Clone)]
pub struct Device {
    pub(crate) device: Arc<wgpu_core::device::Device>,
    pub(crate) label: String,
    /// `device.queue` is `[SameObject]` in the WebGPU spec, so every `queue()` handle shares this label. It starts as the descriptor's `defaultQueue.label`.
    pub(crate) queue_label: Arc<Mutex<String>>,
    // wgpu-core's device only keeps a `Weak` to its queue, so this keeps the queue alive for as long as the device.
    // https://docs.rs/wgpu-core/31.0.1/src/wgpu_core/device/resource.rs.html#237
    pub(crate) queue: Arc<wgpu_core::device::queue::Queue>,
    pub(crate) error_handler: Arc<ErrorHandler>,
    pub(crate) lost: DeviceLost,
}

impl Device {
    /// Wraps a device and queue that wgpu just created, routing the device's errors to a new [`ErrorHandler`].
    pub(crate) fn new(
        device: Arc<wgpu_core::device::Device>,
        queue: Arc<wgpu_core::device::queue::Queue>,
        label: String,
        queue_label: String,
    ) -> Self {
        let error_handler = ErrorHandler::attach(&device);
        let (on_lost, lost) = DeviceLost::new();
        // Set now: wgpu-core only reports a loss to a closure that's already set.
        device.set_device_lost_closure(on_lost);
        Self {
            device,
            label,
            queue_label: Arc::new(Mutex::new(queue_label)),
            queue,
            error_handler,
            lost,
        }
    }

    pub fn device(&self) -> &Arc<wgpu_core::device::Device> {
        &self.device
    }
}

// references to queue are also saved in device.
pub struct Queue {
    pub queue: Arc<wgpu_core::device::queue::Queue>,
    pub label: Arc<Mutex<String>>,
}

pub struct QuerySet {
    pub(crate) query_set: Arc<wgpu_core::resource::QuerySet>,
    pub(crate) label: String,
    pub(crate) type_: webgpu::GpuQueryType,
    pub(crate) count: u32,
}

/// Why a device was lost.
#[derive(Clone, Debug)]
pub struct DeviceLostInfo {
    pub(crate) reason: webgpu::GpuDeviceLostReason,
    pub(crate) message: String,
}

/// Whether wgpu has reported the device lost, and why.
#[derive(Clone)]
pub(crate) struct DeviceLost(
    futures::future::Shared<futures::channel::oneshot::Receiver<DeviceLostInfo>>,
);

impl DeviceLost {
    /// Returns the closure to give wgpu for this device, and the loss it reports.
    pub(crate) fn new() -> (wgpu_core::device::DeviceLostClosure, Self) {
        let (sender, receiver) = futures::channel::oneshot::channel();
        let closure: wgpu_core::device::DeviceLostClosure = Box::new(move |reason, message| {
            let _ = sender.send(DeviceLostInfo {
                reason: reason.into(),
                message,
            });
        });
        (closure, Self(futures::FutureExt::shared(receiver)))
    }

    /// Resolves once the device is lost. Never resolves if wgpu drops the device without losing it.
    pub(crate) async fn wait(&self) -> DeviceLostInfo {
        match self.0.clone().await {
            Ok(info) => info,
            Err(_) => std::future::pending().await,
        }
    }
}

#[derive(Debug, Clone)]
pub struct GpuError {
    pub(crate) message: String,
    pub(crate) kind: webgpu::GpuErrorKind,
}

// For now, GpuErrorFilter and GpuErrorKind are effectively the same, just with different names.
impl From<webgpu::GpuErrorFilter> for webgpu::GpuErrorKind {
    fn from(filter: webgpu::GpuErrorFilter) -> Self {
        match filter {
            webgpu::GpuErrorFilter::Validation => webgpu::GpuErrorKind::ValidationError,
            webgpu::GpuErrorFilter::OutOfMemory => webgpu::GpuErrorKind::OutOfMemoryError,
            webgpu::GpuErrorFilter::Internal => webgpu::GpuErrorKind::InternalError,
        }
    }
}
impl From<webgpu::GpuErrorKind> for webgpu::GpuErrorFilter {
    fn from(kind: webgpu::GpuErrorKind) -> Self {
        match kind {
            webgpu::GpuErrorKind::ValidationError => webgpu::GpuErrorFilter::Validation,
            webgpu::GpuErrorKind::OutOfMemoryError => webgpu::GpuErrorFilter::OutOfMemory,
            webgpu::GpuErrorKind::InternalError => webgpu::GpuErrorFilter::Internal,
        }
    }
}
