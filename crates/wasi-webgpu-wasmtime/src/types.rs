// Wrappers around `wgpu_*` types
// Every type here should have an explanation as to why we can't use the type directly.

use std::{
    collections::HashMap,
    fmt::Debug,
    ops::Range,
    sync::{Arc, Mutex},
};

use wasmtime::{bail, component::Resource};
use wgpu_core::resource::ParentDevice;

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

pub(crate) enum MapState {
    Unmapped,
    Pending,
    Mapped {
        mapped_range: Range<u64>,
        map_mode: wgpu_types::MapMode,
        /// keeps track of ranges returned by get-mapped-range, since each byte can only be used once
        used_ranges: Vec<Resource<MappedRange>>,
    },
}

impl From<&MapState> for webgpu::GpuBufferMapState {
    fn from(map_state: &MapState) -> Self {
        match map_state {
            MapState::Unmapped => Self::Unmapped,
            MapState::Pending => Self::Pending,
            MapState::Mapped { .. } => Self::Mapped,
        }
    }
}

// wgpu-core only allows reading a read mapping and writing a write mapping, while WebGPU allows both, so the contents the guest sees are kept here where they differ.
// https://docs.rs/wgpu-core/31.0.1/src/wgpu_core/resource.rs.html#310-318
pub struct Buffer {
    pub(crate) buffer: Arc<wgpu_core::resource::Buffer>,
    pub(crate) label: String,
    /// wgpu-core keeps a buffer's map state private, so it's tracked here.
    pub(crate) map_state: MapState,
    /// The buffer's contents.
    /// Only kept in the following cases
    /// - buffers with usage `MAP_WRITE` - can never be written to by the GPU.
    /// - buffers mapped at creation until unmap.
    pub(crate) contents: Option<Arc<Mutex<Box<[u8]>>>>,
}

impl Buffer {
    pub(crate) fn new(
        buffer: Arc<wgpu_core::resource::Buffer>,
        label: String,
        mapped_at_creation: bool,
    ) -> wasmtime::Result<Self> {
        let keeps_contents =
            mapped_at_creation || buffer.usage().contains(wgpu_types::BufferUsages::MAP_WRITE);
        let contents = match keeps_contents {
            true => {
                // stopgap solution to prevent user from just allocating a huge buffer and crashing the host
                // TODO: find a better solution
                let max_buffer_size = buffer.device().limits().max_buffer_size;
                if buffer.size() > max_buffer_size {
                    bail!(
                        "buffer size {} is bigger than maxBufferSize {max_buffer_size}",
                        buffer.size()
                    );
                }
                Some(Arc::new(Mutex::new(
                    vec![0; buffer.size() as usize].into_boxed_slice(),
                )))
            }
            false => None,
        };
        let map_state = match mapped_at_creation {
            true => MapState::Mapped {
                mapped_range: 0..buffer.size(),
                map_mode: wgpu_types::MapMode::Write,
                used_ranges: Vec::new(),
            },
            false => MapState::Unmapped,
        };
        Ok(Self {
            buffer,
            label,
            map_state,
            contents,
        })
    }

    pub(crate) fn get_mapped_range(
        &self,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<Result<MappedRange, webgpu::GetMappedRangeError>> {
        fn operation_error(message: &str) -> Result<MappedRange, webgpu::GetMappedRangeError> {
            Err(webgpu::GetMappedRangeError {
                kind: webgpu::GetMappedRangeErrorKind::OperationError,
                message: message.to_string(),
            })
        }
        // https://www.w3.org/TR/webgpu/#dom-gpubuffer-getmappedrange
        // From the spec:
        // > 2. If any of the following conditions are unsatisfied, throw an OperationError and return.
        // >  - this.[[mapping]] is not null.
        let MapState::Mapped {
            mapped_range,
            map_mode,
            ..
        } = &self.map_state
        else {
            return Ok(operation_error("buffer is not mapped"));
        };
        let offset = offset.unwrap_or(0);
        // > 1. If size is missing:
        // >  1. Let rangeSize be max(0, this.size - offset).
        // > Otherwise, let rangeSize be size.
        let size = size.unwrap_or(self.buffer.size().saturating_sub(offset));
        // >  - offset is a multiple of 8.
        if !offset.is_multiple_of(8) {
            return Ok(operation_error("offset must be a multiple of 8"));
        }
        // >  - rangeSize is a multiple of 4.
        if !size.is_multiple_of(4) {
            return Ok(operation_error("size must be a multiple of 4"));
        }
        let range = offset..offset.saturating_add(size);
        // >  - offset ≥ this.[[mapping]].range[0].
        // >  - offset + rangeSize ≤ this.[[mapping]].range[1].
        if range.start < mapped_range.start || range.end > mapped_range.end {
            return Ok(operation_error("range is outside the mapped range"));
        }
        // >  - [offset, offset + rangeSize) does not overlap another range in this.[[mapping]].views.
        // TODO: #85 once `get-mapped-range` returns a resource, check this here.
        Ok(Ok(match map_mode {
            wgpu_types::MapMode::Read => MappedRange::Read {
                buffer: Arc::clone(&self.buffer),
                range,
                contents: None,
            },
            wgpu_types::MapMode::Write => {
                let Some(contents) = &self.contents else {
                    bail!("a buffer mapped for writing has no contents");
                };
                MappedRange::Write {
                    range,
                    contents: Arc::clone(contents),
                }
            }
        }))
    }
}

// TODO: #85 this struct is already designed to fit well with https://github.com/WebAssembly/wasi-webgpu/issues/85
pub(crate) enum MappedRange {
    Read {
        range: Range<u64>,
        /// only kept so we can call wgpu's get_mapped_range later, to set contents field
        buffer: Arc<wgpu_core::resource::Buffer>,
        /// Lazy. Starts with None, and only set if guest tries to write to it, since in that case the next read needs to see it.
        /// Dropped at unmap
        contents: Option<Box<[u8]>>,
    },
    Write {
        range: Range<u64>,
        contents: Arc<Mutex<Box<[u8]>>>,
    },
    // TODO:#85 remove the allow once we make use of Detached
    #[allow(dead_code)]
    Detached,
}

impl MappedRange {
    /// Get mapped range.
    /// Returns None if detached.
    pub(crate) fn range(&self) -> Option<&Range<u64>> {
        match self {
            Self::Read { range, .. } | Self::Write { range, .. } => Some(range),
            Self::Detached => None,
        }
    }

    /// Returns the whole range.
    pub(crate) fn get_with_copy(&self) -> Result<Vec<u8>, webgpu::GetMappedRangeError> {
        Ok(match self {
            Self::Read {
                buffer,
                range,
                contents,
            } => match contents {
                Some(contents) => contents.to_vec(),
                None => read_mapping(buffer, range)?.read_slice().to_vec(),
            },
            Self::Write { range, contents } => {
                contents.lock().unwrap()[range.start as usize..range.end as usize].to_vec()
            }
            Self::Detached => return Err(detached_error()),
        })
    }

    pub(crate) fn set_with_copy(&mut self, data: &[u8]) -> Result<(), webgpu::GetMappedRangeError> {
        let Some(range) = self.range() else {
            return Err(detached_error());
        };
        // Like `TypedArray.set` on the range: `data` fills its start, and a `RangeError` is thrown if it doesn't fit.
        // https://tc39.es/ecma262/#sec-settypedarrayfromtypedarray
        // From the spec:
        // > 14. If sourceLength + targetOffset > targetLength, throw a RangeError exception.
        if data.len() as u64 > range.end - range.start {
            return Err(webgpu::GetMappedRangeError {
                kind: webgpu::GetMappedRangeErrorKind::RangeError,
                message: format!(
                    "data of {} bytes doesn't fit in the mapped range of {} bytes",
                    data.len(),
                    range.end - range.start,
                ),
            });
        }
        match self {
            Self::Read {
                buffer,
                range,
                contents,
            } => {
                let contents = match contents {
                    Some(contents) => contents,
                    None => contents.insert(read_mapping(buffer, range)?.read_slice().into()),
                };
                contents[..data.len()].copy_from_slice(data);
            }
            Self::Write { range, contents } => {
                contents.lock().unwrap()[range.start as usize..][..data.len()]
                    .copy_from_slice(data);
            }
            Self::Detached => return Err(detached_error()),
        }
        Ok(())
    }
}

fn detached_error() -> webgpu::GetMappedRangeError {
    webgpu::GetMappedRangeError {
        kind: webgpu::GetMappedRangeErrorKind::TypeError,
        message: "the mapped range is detached".to_string(),
    }
}

fn read_mapping(
    buffer: &Arc<wgpu_core::resource::Buffer>,
    range: &Range<u64>,
) -> Result<wgpu_core::resource::BufferMapping, webgpu::GetMappedRangeError> {
    buffer
        .get_mapped_range(range.start, Some(range.end - range.start))
        .map_err(|e| webgpu::GetMappedRangeError {
            kind: webgpu::GetMappedRangeErrorKind::OperationError,
            message: e.to_string(),
        })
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
