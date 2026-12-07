use core::slice;
use futures::channel::oneshot;
use shared::{FuturePipeMap, StreamPipeMap};
use std::{borrow::Cow, collections::HashMap, fmt, num::NonZeroU64, sync::Arc};
use wasmtime::{
    bail,
    component::{Access, Accessor, FutureReader, Resource, StreamReader},
};
use wgpu_types::error::{ErrorType, WebGpuError};

use crate::{
    to_core_conversions::ToCore,
    types::{
        Buffer, CommandEncoder, CompilationInfo, CompilationMessage, ComputePassEncoder,
        ComputePipeline, Device, DeviceLost, ErrorHandler, QuerySet, Queue, RenderBundleEncoder,
        RenderBundleEncoderInner, RenderPassEncoder, RenderPipeline, ShaderModule, Texture,
        WgslLanguageFeatures,
    },
    wasi::webgpu::webgpu,
    Owned, WasiWebGpuCtx, WasiWebGpuCtxView, PREFERRED_CANVAS_FORMAT,
};

impl<'a> webgpu::Host for WasiWebGpuCtx<'a> {
    fn get_gpu(&mut self) -> wasmtime::Result<Resource<webgpu::Gpu>> {
        Ok(Resource::new_own(0))
    }
}

impl<'a> webgpu::HostRecordGpuPipelineConstantValue for WasiWebGpuCtx<'a> {
    fn new(&mut self) -> wasmtime::Result<Resource<webgpu::RecordGpuPipelineConstantValue>> {
        Ok(self.table.push(HashMap::new())?)
    }

    fn add(
        &mut self,
        record: Resource<webgpu::RecordGpuPipelineConstantValue>,
        key: String,
        value: webgpu::GpuPipelineConstantValue,
    ) -> wasmtime::Result<()> {
        let record = self.table.get_mut(&record)?;
        record.insert(key, value);
        Ok(())
    }

    fn get(
        &mut self,
        record: Resource<webgpu::RecordGpuPipelineConstantValue>,
        key: String,
    ) -> wasmtime::Result<Option<webgpu::GpuPipelineConstantValue>> {
        let record = self.table.get(&record)?;
        let value = record.get(&key).copied();
        Ok(value)
    }

    fn has(
        &mut self,
        record: Resource<webgpu::RecordGpuPipelineConstantValue>,
        key: String,
    ) -> wasmtime::Result<bool> {
        let record = self.table.get(&record)?;
        Ok(record.contains_key(&key))
    }

    fn remove(
        &mut self,
        record: Resource<webgpu::RecordGpuPipelineConstantValue>,
        key: String,
    ) -> wasmtime::Result<()> {
        let record = self.table.get_mut(&record)?;
        record.remove(&key);
        Ok(())
    }

    fn keys(
        &mut self,
        record: Resource<webgpu::RecordGpuPipelineConstantValue>,
    ) -> wasmtime::Result<Vec<String>> {
        let record = self.table.get(&record)?;
        let keys = record.keys().cloned().collect();
        Ok(keys)
    }

    fn values(
        &mut self,
        record: Resource<webgpu::RecordGpuPipelineConstantValue>,
    ) -> wasmtime::Result<Vec<webgpu::GpuPipelineConstantValue>> {
        let record = self.table.get(&record)?;
        let values = record.values().copied().collect();
        Ok(values)
    }

    fn entries(
        &mut self,
        record: Resource<webgpu::RecordGpuPipelineConstantValue>,
    ) -> wasmtime::Result<Vec<(String, webgpu::GpuPipelineConstantValue)>> {
        let record = self.table.get(&record)?;
        let entries = record.iter().map(|(k, v)| (k.clone(), *v)).collect();
        Ok(entries)
    }

    fn drop(
        &mut self,
        record: Resource<webgpu::RecordGpuPipelineConstantValue>,
    ) -> wasmtime::Result<()> {
        self.table.delete(record)?;
        Ok(())
    }
}

impl<'a> webgpu::HostRecordOptionGpuSize64 for WasiWebGpuCtx<'a> {
    fn new(&mut self) -> wasmtime::Result<Resource<webgpu::RecordOptionGpuSize64>> {
        let record = std::collections::HashMap::new();
        Ok(self.table.push(record)?)
    }
    fn add(
        &mut self,
        record: Resource<webgpu::RecordOptionGpuSize64>,
        key: String,
        value: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let record = self.table.get_mut(&record)?;
        record.insert(key, value);
        Ok(())
    }
    fn get(
        &mut self,
        record: Resource<webgpu::RecordOptionGpuSize64>,
        key: String,
    ) -> wasmtime::Result<Option<Option<webgpu::GpuSize64>>> {
        let record = self.table.get(&record)?;
        Ok(record.get(&key).copied())
    }
    fn has(
        &mut self,
        record: Resource<webgpu::RecordOptionGpuSize64>,
        key: String,
    ) -> wasmtime::Result<bool> {
        let record = self.table.get(&record)?;
        Ok(record.contains_key(&key))
    }
    fn remove(
        &mut self,
        record: Resource<webgpu::RecordOptionGpuSize64>,
        key: String,
    ) -> wasmtime::Result<()> {
        let record = self.table.get_mut(&record)?;
        record.remove(&key);
        Ok(())
    }
    fn keys(
        &mut self,
        record: Resource<webgpu::RecordOptionGpuSize64>,
    ) -> wasmtime::Result<Vec<String>> {
        let record = self.table.get(&record)?;
        Ok(record.keys().cloned().collect())
    }
    fn values(
        &mut self,
        record: Resource<webgpu::RecordOptionGpuSize64>,
    ) -> wasmtime::Result<Vec<Option<webgpu::GpuSize64>>> {
        let record = self.table.get(&record)?;
        Ok(record.values().cloned().collect())
    }
    fn entries(
        &mut self,
        record: Resource<webgpu::RecordOptionGpuSize64>,
    ) -> wasmtime::Result<Vec<(String, Option<webgpu::GpuSize64>)>> {
        let record = self.table.get(&record)?;
        Ok(record.iter().map(|(k, v)| (k.clone(), *v)).collect())
    }
    fn drop(&mut self, record: Resource<webgpu::RecordOptionGpuSize64>) -> wasmtime::Result<()> {
        self.table.delete(record)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuDevice for WasiWebGpuCtx<'a> {
    fn adapter_info(
        &mut self,
        device: Resource<Device>,
    ) -> wasmtime::Result<Resource<webgpu::GpuAdapterInfo>> {
        let adapter_id = **self.table.get(&device)?.adapter;
        let info = self.instance.adapter_get_info(adapter_id);
        let info = self.table.push(info)?;
        Ok(info)
    }

    fn create_command_encoder(
        &mut self,
        device: Resource<Device>,
        descriptor: Option<webgpu::GpuCommandEncoderDescriptor>,
    ) -> wasmtime::Result<Resource<CommandEncoder>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        let (command_encoder_id, err) = self.instance.device_create_command_encoder(
            device_id,
            &descriptor
                .map(|d| d.to_core(self.table))
                .unwrap_or(wgpu_types::CommandEncoderDescriptor::default()),
            None,
        );

        error_handler.handle_possible_error(err);

        let command_encoder = self.table.push(CommandEncoder {
            command_encoder_id: Owned::new(self.instance, command_encoder_id),
            error_handler,
        })?;
        Ok(command_encoder)
    }

    fn create_shader_module(
        &mut self,
        device: Resource<Device>,
        descriptor: webgpu::GpuShaderModuleDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuShaderModule>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        let code =
            wgpu_core::pipeline::ShaderModuleSource::Wgsl(Cow::Owned(descriptor.code.to_owned()));
        let (shader, err) = self.instance.device_create_shader_module(
            device_id,
            &descriptor.to_core(self.table),
            code,
            None,
        );

        let compilation_messages: Arc<[CompilationMessage]> = match &err {
            Some(err) => Arc::new([CompilationMessage::from_error(err)]),
            None => Arc::new([]),
        };
        error_handler.handle_possible_error(err);

        Ok(self.table.push(ShaderModule {
            shader_module_id: Owned::new(self.instance, shader),
            compilation_messages,
        })?)
    }

    fn create_render_pipeline(
        &mut self,
        device: Resource<Device>,
        descriptor: webgpu::GpuRenderPipelineDescriptor,
    ) -> wasmtime::Result<Resource<RenderPipeline>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        let (render_pipeline_id, err) = self.instance.device_create_render_pipeline(
            device_id,
            &descriptor.to_core(self.table),
            None,
        );

        error_handler.handle_possible_error(err);

        let render_pipeline = self.table.push(RenderPipeline {
            render_pipeline_id: Owned::new(self.instance, render_pipeline_id),
            error_handler,
        })?;
        Ok(render_pipeline)
    }

    fn queue(&mut self, device: Resource<Device>) -> wasmtime::Result<Resource<webgpu::GpuQueue>> {
        let device = self.table.get(&device)?;
        let queue = Queue {
            queue: Arc::clone(&device.queue),
            error_handler: Arc::clone(&device.error_handler),
        };
        Ok(self.table.push(queue)?)
    }

    fn features(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
    ) -> wasmtime::Result<Resource<webgpu::GpuSupportedFeatures>> {
        let device = *self.table.get(&device)?.device_id();
        let features = self.instance.device_features(device);
        Ok(self.table.push(features)?)
    }

    fn limits(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
    ) -> wasmtime::Result<Resource<webgpu::GpuSupportedLimits>> {
        let device = *self.table.get(&device)?.device_id();
        let limits = self.instance.device_limits(device);
        Ok(self.table.push(limits)?)
    }

    fn destroy(&mut self, device: Resource<webgpu::GpuDevice>) -> wasmtime::Result<()> {
        let device_id = *self.table.get(&device)?.device_id();
        self.instance.device_destroy(device_id);
        // `device_destroy` only marks the device invalid. wgpu reports it lost later, once a poll finds its queue empty, and nothing else would poll an idle device.
        // https://docs.rs/wgpu-core/30.0.1/src/wgpu_core/device/global.rs.html#1959-1966
        self.request_poll();
        Ok(())
    }

    fn create_buffer(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuBufferDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuBuffer>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);
        let descriptor = descriptor.to_core(self.table);

        let size = descriptor.size;
        let usage = descriptor.usage;
        let map_state = match descriptor.mapped_at_creation {
            true => webgpu::GpuBufferMapState::Mapped,
            false => webgpu::GpuBufferMapState::Unmapped,
        };

        let (buffer_id, err) = self
            .instance
            .device_create_buffer(device_id, &descriptor, None);

        error_handler.handle_possible_error(err);

        let buffer = Buffer {
            buffer_id: Owned::new(self.instance, buffer_id),
            size,
            usage,
            map_state,
            error_handler,
        };

        Ok(self.table.push(buffer)?)
    }

    fn create_texture(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuTextureDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuTexture>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        let descriptor = descriptor.to_core(self.table);
        let (texture_id, err) = self
            .instance
            .device_create_texture(device_id, &descriptor, None);

        error_handler.handle_possible_error(err);

        Ok(self.table.push(Texture::new(
            Owned::new(self.instance, texture_id),
            &descriptor,
            error_handler,
        ))?)
    }

    fn create_sampler(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: Option<webgpu::GpuSamplerDescriptor>,
    ) -> wasmtime::Result<Resource<webgpu::GpuSampler>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        let descriptor = descriptor
            .map(|d| d.to_core(self.table))
            // https://www.w3.org/TR/webgpu/#dictdef-gpusamplerdescriptor
            .unwrap_or_else(|| wgpu_core::resource::SamplerDescriptor {
                label: None,
                address_modes: [wgpu_types::AddressMode::ClampToEdge; 3],
                mag_filter: wgpu_types::FilterMode::Nearest,
                min_filter: wgpu_types::FilterMode::Nearest,
                mipmap_filter: wgpu_types::MipmapFilterMode::Nearest,
                lod_min_clamp: 0.0,
                lod_max_clamp: 32.0,
                compare: None,
                // TODO: make sure that anisotropy_clamp actually corresponds to maxAnisotropy
                anisotropy_clamp: 1,
                // border_color is not present in WebGPU
                border_color: None,
            });

        let (sampler, err) = self
            .instance
            .device_create_sampler(device_id, &descriptor, None);

        error_handler.handle_possible_error(err);

        Ok(self.table.push(Owned::new(self.instance, sampler))?)
    }

    fn create_bind_group_layout(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuBindGroupLayoutDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuBindGroupLayout>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        let (bind_group_layout, err) = self.instance.device_create_bind_group_layout(
            device_id,
            &descriptor.to_core(self.table)?,
            None,
        );

        error_handler.handle_possible_error(err);

        Ok(self
            .table
            .push(Owned::new(self.instance, bind_group_layout))?)
    }

    fn create_pipeline_layout(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuPipelineLayoutDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuPipelineLayout>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        let (pipeline_layout, err) = self.instance.device_create_pipeline_layout(
            device_id,
            &descriptor.to_core(self.table),
            None,
        );

        error_handler.handle_possible_error(err);

        Ok(self
            .table
            .push(Owned::new(self.instance, pipeline_layout))?)
    }

    fn create_bind_group(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuBindGroupDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuBindGroup>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        // Views created for `GpuBindingResource::GpuTexture`. The bind group keeps its own reference to each one, so they're released once it's created.
        let mut implicit_views = Vec::new();

        // not using to_core for conversion since we need instance or self for `GpuBindingResource::GpuTexture`
        let descriptor = wgpu_core::binding_model::BindGroupDescriptor {
            label: descriptor.label.map(|l| l.into()),
            layout: descriptor.layout.to_core(self.table),
            entries: descriptor
                .entries
                .into_iter()
                .map(|entry| wgpu_core::binding_model::BindGroupEntry {
                    binding: entry.binding,
                    resource: match entry.resource {
                        webgpu::GpuBindingResource::GpuBuffer(buffer) => {
                            let binding = webgpu::GpuBufferBinding {
                                buffer,
                                offset: None,
                                size: None,
                            };
                            wgpu_core::binding_model::BindingResource::Buffer(
                                binding.to_core(self.table),
                            )
                        }
                        webgpu::GpuBindingResource::GpuBufferBinding(buffer) => {
                            wgpu_core::binding_model::BindingResource::Buffer(
                                buffer.to_core(self.table),
                            )
                        }
                        webgpu::GpuBindingResource::GpuSampler(sampler) => {
                            wgpu_core::binding_model::BindingResource::Sampler(
                                sampler.to_core(self.table),
                            )
                        }
                        webgpu::GpuBindingResource::GpuTexture(texture) => {
                            let view =
                                webgpu::HostGpuTexture::create_view(self, texture, None).unwrap();
                            let view = self.table.delete(view).unwrap();
                            let view_id = *view;
                            implicit_views.push(view);
                            wgpu_core::binding_model::BindingResource::TextureView(view_id)
                        }
                        webgpu::GpuBindingResource::GpuTextureView(texture_view) => {
                            wgpu_core::binding_model::BindingResource::TextureView(
                                texture_view.to_core(self.table),
                            )
                        }
                    },
                })
                .collect(),
        };

        let (bind_group, err) =
            self.instance
                .device_create_bind_group(device_id, &descriptor, None);
        drop(implicit_views);

        error_handler.handle_possible_error(err);

        Ok(self.table.push(Owned::new(self.instance, bind_group))?)
    }

    fn create_compute_pipeline(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuComputePipelineDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuComputePipeline>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        let (compute_pipeline_id, err) = self.instance.device_create_compute_pipeline(
            device_id,
            &descriptor.to_core(self.table),
            None,
        );

        error_handler.handle_possible_error(err);

        Ok(self.table.push(ComputePipeline {
            compute_pipeline_id: Owned::new(self.instance, compute_pipeline_id),
            error_handler,
        })?)
    }

    fn create_render_bundle_encoder(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuRenderBundleEncoderDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuRenderBundleEncoder>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);
        let render_bundle_encoder = wgpu_core::command::RenderBundleEncoder::new(
            &descriptor.to_core(self.table),
            None,
            device_id,
        )?;
        let render_bundle_encoder =
            self.table
                .push(RenderBundleEncoder::new(RenderBundleEncoderInner {
                    render_bundle_encoder,
                    error_handler,
                }))?;
        Ok(render_bundle_encoder)
    }

    fn create_query_set(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuQuerySetDescriptor,
    ) -> wasmtime::Result<Result<Resource<webgpu::GpuQuerySet>, webgpu::CreateQuerySetError>> {
        let device = self.table.get(&device)?;
        let device_id = *device.device_id();
        let error_handler = Arc::clone(&device.error_handler);

        let type_ = descriptor.type_;
        let count = descriptor.count;
        let (query_set, err) =
            self.instance
                .device_create_query_set(device_id, &descriptor.to_core(self.table), None);

        error_handler.handle_possible_error(err);

        Ok(Ok(self.table.push(QuerySet {
            query_set_id: Owned::new(self.instance, query_set),
            type_,
            count,
        })?))
    }

    fn label(&mut self, _device: Resource<webgpu::GpuDevice>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-device.label")
    }

    fn set_label(
        &mut self,
        _device: Resource<webgpu::GpuDevice>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-device.set-label")
    }

    fn push_error_scope(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        filter: webgpu::GpuErrorFilter,
    ) -> wasmtime::Result<()> {
        let device = self.table.get(&device)?;
        device.error_handler.push_scope(filter);
        Ok(())
    }

    fn drop(&mut self, device: Resource<webgpu::GpuDevice>) -> wasmtime::Result<()> {
        self.table.delete(device)?;
        Ok(())
    }
}

impl<T: Send + WasiWebGpuCtxView> webgpu::HostGpuDeviceWithStore<T> for crate::HasWasiWebGpuCtx {
    async fn create_compute_pipeline_async(
        accessor: &Accessor<T, Self>,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuComputePipelineDescriptor,
    ) -> wasmtime::Result<Result<Resource<webgpu::GpuComputePipeline>, webgpu::CreatePipelineError>>
    {
        accessor.with(|mut access| {
            let ctx = access.get();
            let device = ctx.table.get(&device)?;
            let device_id = *device.device_id();
            let error_handler = Arc::clone(&device.error_handler);

            let (compute_pipeline_id, err) = ctx.instance.device_create_compute_pipeline(
                device_id,
                &descriptor.to_core(ctx.table),
                None,
            );

            let compute_pipeline_id = Owned::new(ctx.instance, compute_pipeline_id);
            if let Some(error) = create_pipeline_error(err) {
                return Ok(Err(error));
            }

            Ok(Ok(ctx.table.push(ComputePipeline {
                compute_pipeline_id,
                error_handler,
            })?))
        })
    }

    async fn create_render_pipeline_async(
        accessor: &Accessor<T, Self>,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuRenderPipelineDescriptor,
    ) -> wasmtime::Result<Result<Resource<webgpu::GpuRenderPipeline>, webgpu::CreatePipelineError>>
    {
        accessor.with(|mut access| {
            let ctx = access.get();
            let device = ctx.table.get(&device)?;
            let device_id = *device.device_id();
            let error_handler = Arc::clone(&device.error_handler);

            let (render_pipeline_id, err) = ctx.instance.device_create_render_pipeline(
                device_id,
                &descriptor.to_core(ctx.table),
                None,
            );

            let render_pipeline_id = Owned::new(ctx.instance, render_pipeline_id);
            if let Some(error) = create_pipeline_error(err) {
                return Ok(Err(error));
            }

            let render_pipeline = ctx.table.push(RenderPipeline {
                render_pipeline_id,
                error_handler,
            })?;
            Ok(Ok(render_pipeline))
        })
    }

    async fn pop_error_scope(
        accessor: &Accessor<T, Self>,
        device: Resource<webgpu::GpuDevice>,
    ) -> wasmtime::Result<Result<Option<Resource<webgpu::GpuError>>, webgpu::PopErrorScopeError>>
    {
        accessor.with(|mut access| {
            let ctx = access.get();
            let device = ctx.table.get(&device)?;
            let error = device.error_handler.pop_scope();
            let error = error.map(|error| error.map(|error| ctx.table.push(error).unwrap()));
            Ok(error)
        })
    }

    fn on_uncaptured_error(
        mut access: Access<T, Self>,
        device: Resource<webgpu::GpuDevice>,
    ) -> wasmtime::Result<StreamReader<Resource<webgpu::GpuError>>> {
        let ctx = access.get();
        let receiver = ctx
            .table
            .get(&device)
            .unwrap()
            .error_handler
            .new_error_receiver();
        Ok(StreamReader::new(
            access,
            StreamPipeMap(receiver, |data: &mut T, err| {
                Ok(data.webgpu_ctx().table.push(err)?)
            }),
        )
        .unwrap())
    }

    fn lost(
        mut access: Access<T, Self>,
        device: Resource<webgpu::GpuDevice>,
    ) -> wasmtime::Result<FutureReader<Resource<webgpu::GpuDeviceLostInfo>>> {
        let lost = access.get().table.get(&device)?.lost.clone();
        FutureReader::new(
            access,
            FuturePipeMap(
                Box::pin(async move { lost.wait().await }),
                Some(|data: &mut T, info| Ok(data.webgpu_ctx().table.push(info)?)),
            ),
        )
    }
}

impl<'a> webgpu::HostGpuTexture for WasiWebGpuCtx<'a> {
    fn create_view(
        &mut self,
        texture: Resource<Texture>,
        descriptor: Option<webgpu::GpuTextureViewDescriptor>,
    ) -> wasmtime::Result<Resource<webgpu::GpuTextureView>> {
        let texture = self.table.get(&texture)?;
        let texture_id = *texture.texture_id;
        let error_handler = Arc::clone(&texture.error_handler);
        let (texture_view, err) = self.instance.texture_create_view(
            texture_id,
            &descriptor
                .map(|d| d.to_core(self.table))
                .unwrap_or(wgpu_core::resource::TextureViewDescriptor::default()),
            None,
        );
        error_handler.handle_possible_error(err);
        Ok(self.table.push(Owned::new(self.instance, texture_view))?)
    }

    fn destroy(&mut self, texture: Resource<webgpu::GpuTexture>) -> wasmtime::Result<()> {
        let texture = *self.table.get(&texture)?.texture_id;
        self.instance.texture_destroy(texture);
        Ok(())
    }

    fn width(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuIntegerCoordinateOut> {
        let texture = self.table.get(&texture)?;
        Ok(texture.width)
    }

    fn height(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuIntegerCoordinateOut> {
        let texture = self.table.get(&texture)?;
        Ok(texture.height)
    }

    fn depth_or_array_layers(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuIntegerCoordinateOut> {
        let texture = self.table.get(&texture)?;
        Ok(texture.depth_or_array_layers)
    }

    fn mip_level_count(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuIntegerCoordinateOut> {
        let texture = self.table.get(&texture)?;
        Ok(texture.mip_level_count)
    }

    fn sample_count(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuSize32Out> {
        let texture = self.table.get(&texture)?;
        Ok(texture.sample_count)
    }

    fn dimension(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuTextureDimension> {
        let texture = self.table.get(&texture)?;
        Ok(texture.dimension.into())
    }

    fn format(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuTextureFormat> {
        let texture = self.table.get(&texture)?;
        texture.format.try_into()
    }

    fn usage(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuTextureUsage> {
        let texture = self.table.get(&texture)?;
        texture.usage.try_into()
    }

    fn texture_binding_view_dimension(
        &mut self,
        _texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<Option<webgpu::GpuTextureViewDimension>> {
        bail!("TODO: gpu-texture.texture-binding-view-dimension")
    }

    fn label(&mut self, _self_: Resource<webgpu::GpuTexture>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-texture.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuTexture>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-texture.set-label")
    }

    fn drop(&mut self, texture: Resource<webgpu::GpuTexture>) -> wasmtime::Result<()> {
        self.table.delete(texture)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuTextureView for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<webgpu::GpuTextureView>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-texture-view.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuTextureView>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-texture-view.set-label")
    }

    fn drop(&mut self, view: Resource<webgpu::GpuTextureView>) -> wasmtime::Result<()> {
        self.table.delete(view)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuCommandBuffer for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<webgpu::GpuCommandBuffer>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-command-buffer.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuCommandBuffer>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-command-buffer.set-label")
    }

    fn drop(&mut self, command_buffer: Resource<webgpu::GpuCommandBuffer>) -> wasmtime::Result<()> {
        self.table.delete(command_buffer)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuShaderModule for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<webgpu::GpuShaderModule>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-shader-module.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuShaderModule>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-shader-module.set-label")
    }

    fn drop(&mut self, shader: Resource<webgpu::GpuShaderModule>) -> wasmtime::Result<()> {
        self.table.delete(shader)?;
        Ok(())
    }
}

impl<T: Send> webgpu::HostGpuShaderModuleWithStore<T> for crate::HasWasiWebGpuCtx {
    async fn get_compilation_info(
        accessor: &Accessor<T, Self>,
        shader: Resource<webgpu::GpuShaderModule>,
    ) -> wasmtime::Result<Resource<webgpu::GpuCompilationInfo>> {
        accessor.with(|mut access| {
            let table = access.get().table;
            let messages = Arc::clone(&table.get(&shader)?.compilation_messages);
            Ok(table.push(CompilationInfo { messages })?)
        })
    }
}

impl<'a> webgpu::HostGpuRenderPipeline for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<RenderPipeline>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-render-pipeline.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<RenderPipeline>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-render-pipeline.set-label")
    }

    fn get_bind_group_layout(
        &mut self,
        pipeline: Resource<RenderPipeline>,
        index: u32,
    ) -> wasmtime::Result<Resource<webgpu::GpuBindGroupLayout>> {
        let pipeline = self.table.get(&pipeline)?;
        let pipeline_id = *pipeline.render_pipeline_id;
        let error_handler = Arc::clone(&pipeline.error_handler);
        let (layout, err) =
            self.instance
                .render_pipeline_get_bind_group_layout(pipeline_id, index, None);
        error_handler.handle_possible_error(err);
        Ok(self.table.push(Owned::new(self.instance, layout))?)
    }

    fn drop(&mut self, pipeline: Resource<webgpu::GpuRenderPipeline>) -> wasmtime::Result<()> {
        self.table.delete(pipeline)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuAdapter for WasiWebGpuCtx<'a> {
    fn features(
        &mut self,
        adapter: Resource<webgpu::GpuAdapter>,
    ) -> wasmtime::Result<Resource<webgpu::GpuSupportedFeatures>> {
        let adapter = ***self.table.get(&adapter)?;
        let features = self.instance.adapter_features(adapter);
        Ok(self.table.push(features)?)
    }

    fn limits(
        &mut self,
        adapter: Resource<webgpu::GpuAdapter>,
    ) -> wasmtime::Result<Resource<webgpu::GpuSupportedLimits>> {
        let adapter = ***self.table.get(&adapter)?;
        let limits = self.instance.adapter_limits(adapter);
        Ok(self.table.push(limits)?)
    }

    fn info(
        &mut self,
        adapter: Resource<webgpu::GpuAdapter>,
    ) -> wasmtime::Result<Resource<webgpu::GpuAdapterInfo>> {
        let adapter_id = ***self.table.get(&adapter)?;
        let info = self.instance.adapter_get_info(adapter_id);
        Ok(self.table.push(info)?)
    }

    fn drop(&mut self, adapter: Resource<webgpu::GpuAdapter>) -> wasmtime::Result<()> {
        self.table.delete(adapter)?;
        Ok(())
    }
}

impl<T: Send> webgpu::HostGpuAdapterWithStore<T> for crate::HasWasiWebGpuCtx {
    async fn request_device(
        accessor: &Accessor<T, Self>,
        adapter: Resource<webgpu::GpuAdapter>,
        descriptor: Option<webgpu::GpuDeviceDescriptor>,
    ) -> wasmtime::Result<Result<Resource<webgpu::GpuDevice>, webgpu::RequestDeviceError>> {
        accessor.with(|mut access| {
            let ctx = access.get();
            let table = ctx.table;
            let adapter = Arc::clone(table.get(&adapter)?);

            let descriptor = match descriptor {
                Some(desc) => wgpu_types::DeviceDescriptor {
                    label: desc.label.map(|l| l.into()),
                    required_features: match desc.required_features.map(|f| f.to_core(table)) {
                        Some(Ok(features)) => features,
                        Some(Err(error)) => return Ok(Err(error)),
                        None => wgpu_types::Features::default(),
                    },
                    required_limits: match desc.required_limits {
                        Some(limits) => match table.get(&limits)?.to_core(table) {
                            Ok(limits) => limits,
                            Err(error) => return Ok(Err(error)),
                        },
                        None => wgpu_types::Limits::defaults(),
                    },
                    // TODO: use descriptor.default_queue?
                    // trace is not present in WebGPU
                    trace: wgpu_types::Trace::default(),
                    // Don't enable any experimental features
                    experimental_features: wgpu_types::ExperimentalFeatures::disabled(),
                    // memory_hints is not present in WebGPU, comes from options
                    memory_hints: ctx.options.device_memory_hints.clone(),
                },
                None => wgpu_types::DeviceDescriptor::default(),
            };

            let device_queue_result =
                ctx.instance
                    .adapter_request_device(**adapter, &descriptor, None, None);

            Ok(match device_queue_result {
                Ok((device_id, queue_id)) => {
                    let (on_lost, lost) = DeviceLost::new();
                    ctx.instance
                        .device_set_device_lost_closure(device_id, on_lost);
                    let device = table.push(Device {
                        device: Arc::new(Owned::new(ctx.instance, device_id)),
                        queue: Arc::new(Owned::new(ctx.instance, queue_id)),
                        adapter,
                        error_handler: Arc::new(ErrorHandler::default()),
                        lost,
                    })?;
                    Ok(device)
                }

                Err(err) => {
                    let message = err.to_string();
                    // https://www.w3.org/TR/webgpu/#dom-gpuadapter-requestdevice
                    match err {
                        wgpu_core::instance::RequestDeviceError::UnsupportedFeature(_) => {
                            // From the spec:
                            // > 1. If any of the following requirements are unmet:
                            // >  - The set of values in descriptor.requiredFeatures must be a subset of those in adapter.[[features]].
                            // > Then issue the following steps on contentTimeline and return:
                            // >  1. Reject promise with a TypeError.
                            Err(webgpu::RequestDeviceError {
                                kind: webgpu::RequestDeviceErrorKind::TypeError,
                                message,
                            })
                        }
                        wgpu_core::instance::RequestDeviceError::LimitsExceeded(_) => {
                            // From the spec:
                            // > 2. All of the requirements in the following steps must be met.
                            // >  2. For each [key, value] in descriptor.requiredLimits for which value is not undefined:
                            // >   1. key must be the name of a member of supported limits.
                            // >   2. value must be no better than adapter.[[limits]][key].
                            // >   3. If key’s class is alignment, value must be a power of 2 less than 232.
                            // > 3. If any are unmet, issue the following steps on contentTimeline and return:
                            // >  1. Reject promise with an OperationError.
                            Err(webgpu::RequestDeviceError {
                                kind: webgpu::RequestDeviceErrorKind::OperationError,
                                message,
                            })
                        }
                        err => bail!("TODO: unhandled request device error: {:#?}", err),
                    }
                }
            })
        })
    }
}

impl<'a> webgpu::HostGpuQueue for WasiWebGpuCtx<'a> {
    fn submit(
        &mut self,
        queue: Resource<webgpu::GpuQueue>,
        val: Vec<Resource<webgpu::GpuCommandBuffer>>,
    ) -> wasmtime::Result<()> {
        let command_buffers = val
            .into_iter()
            .map(|buffer| Ok(**self.table.get(&buffer)?))
            .collect::<wasmtime::Result<Vec<_>>>()?;
        let queue = self.table.get(&queue)?;
        let result = self
            .instance
            .queue_submit(**queue.queue, &command_buffers)
            .map_err(|(_, err)| err);
        queue.error_handler.handle_possible_error(result.err());
        Ok(())
    }

    fn write_buffer_with_copy(
        &mut self,
        queue: Resource<webgpu::GpuQueue>,
        buffer: Resource<webgpu::GpuBuffer>,
        buffer_offset: webgpu::GpuSize64,
        data: Vec<u8>,
        data_offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<Result<(), webgpu::WriteBufferError>> {
        let buffer_id = *self.table.get(&buffer)?.buffer_id;
        let queue = self.table.get(&queue)?;
        // https://www.w3.org/TR/webgpu/#dom-gpuqueue-writebuffer
        // From the spec:
        // > 4. If any of the following conditions are unsatisfied, throw an OperationError and return.
        // >  - contentsSize ≥ 0.
        // >  - dataOffset + contentsSize ≤ dataSize.
        // >  - contentsSize, converted to bytes, is a multiple of 4 bytes.
        // `data_offset` and `size` come from the guest, so they are converted and sliced with checked operations instead of panicking.
        let operation_error = |message: String| {
            Ok(Err(webgpu::WriteBufferError {
                kind: webgpu::WriteBufferErrorKind::OperationError,
                message,
            }))
        };
        let contents = usize::try_from(data_offset.unwrap_or(0))
            .ok()
            .and_then(|start| data.get(start..))
            .and_then(|rest| match size {
                None => Some(rest),
                Some(size) => rest.get(..usize::try_from(size).ok()?),
            });
        let Some(data) = contents else {
            let data_offset = data_offset.unwrap_or(0);
            return operation_error(match size {
                Some(size) => format!(
                    "data-offset {data_offset} + size {size} is out of range for data of length {}",
                    data.len()
                ),
                None => format!(
                    "data-offset {data_offset} is out of range for data of length {}",
                    data.len()
                ),
            });
        };
        if data.len() % 4 != 0 {
            return operation_error(format!(
                "write size {} is not a multiple of 4 bytes",
                data.len()
            ));
        }
        let result =
            self.instance
                .queue_write_buffer(**queue.queue, buffer_id, buffer_offset, data);
        queue.error_handler.handle_possible_error(result.err());
        Ok(Ok(()))
    }

    fn write_texture_with_copy(
        &mut self,
        queue: Resource<webgpu::GpuQueue>,
        destination: webgpu::GpuTexelCopyTextureInfo,
        data: Vec<u8>,
        data_layout: webgpu::GpuTexelCopyBufferLayout,
        size: webgpu::GpuExtent3D,
    ) -> wasmtime::Result<()> {
        let destination = destination.to_core(self.table);
        let data_layout = data_layout.to_core(self.table);
        let size = size.to_core(self.table);
        let queue = self.table.get(&queue)?;
        let result = self.instance.queue_write_texture(
            **queue.queue,
            &destination,
            &data,
            &data_layout,
            &size,
        );
        queue.error_handler.handle_possible_error(result.err());
        Ok(())
    }

    fn label(&mut self, _self_: Resource<webgpu::GpuQueue>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-queue.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuQueue>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-queue.set-label")
    }

    fn drop(&mut self, queue: Resource<webgpu::GpuQueue>) -> wasmtime::Result<()> {
        self.table.delete(queue)?;
        Ok(())
    }
}

impl<T: Send> webgpu::HostGpuQueueWithStore<T> for crate::HasWasiWebGpuCtx {
    async fn on_submitted_work_done(
        accessor: &Accessor<T, Self>,
        queue: Resource<webgpu::GpuQueue>,
    ) -> wasmtime::Result<()> {
        let receiver = accessor.with(|mut access| -> wasmtime::Result<_> {
            let ctx = access.get();
            let queue_id = **ctx.table.get(&queue)?.queue;
            let (sender, receiver) = oneshot::channel();
            ctx.instance.queue_on_submitted_work_done(
                queue_id,
                Box::new(move || {
                    let _ = sender.send(());
                }),
            );
            ctx.request_poll();
            Ok(receiver)
        })?;
        receiver.await?;

        Ok(())
    }
}

impl<'a> webgpu::HostGpuCommandEncoder for WasiWebGpuCtx<'a> {
    fn begin_render_pass(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        descriptor: webgpu::GpuRenderPassDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuRenderPassEncoder>> {
        let command_encoder = self.table.get(&command_encoder)?;
        let command_encoder_id = *command_encoder.command_encoder_id;
        let error_handler = Arc::clone(&command_encoder.error_handler);
        let timestamp_writes = descriptor.timestamp_writes.map(|tw| tw.to_core(self.table));
        // can't use to_core because depth_stencil_attachment is Option<&x>.
        let depth_stencil_attachment = descriptor
            .depth_stencil_attachment
            .map(|d| d.to_core(self.table));
        let descriptor = wgpu_core::command::RenderPassDescriptor {
            label: descriptor.label.map(|l| l.into()),
            color_attachments: descriptor
                .color_attachments
                .into_iter()
                .map(|c| c.map(|c| c.to_core(self.table)))
                .collect::<Vec<_>>()
                .into(),
            depth_stencil_attachment,
            timestamp_writes,
            occlusion_query_set: descriptor
                .occlusion_query_set
                .map(|oqs| *self.table.get(&oqs).unwrap().query_set_id),
            // multiview_mask is not present in WebGPU
            multiview_mask: None,
            // TODO: self.max_draw_count not used
        };
        let (render_pass, err) = self
            .instance
            .command_encoder_begin_render_pass(command_encoder_id, &descriptor);

        error_handler.handle_possible_error(err);

        Ok(self.table.push(RenderPassEncoder::new(render_pass))?)
    }

    fn finish(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        descriptor: Option<webgpu::GpuCommandBufferDescriptor>,
    ) -> wasmtime::Result<Resource<webgpu::GpuCommandBuffer>> {
        let command_encoder = self.table.get(&command_encoder)?;
        let command_encoder_id = *command_encoder.command_encoder_id;
        let error_handler = Arc::clone(&command_encoder.error_handler);
        let (command_buffer, err) = self.instance.command_encoder_finish(
            command_encoder_id,
            &descriptor
                .map(|d| d.to_core(self.table))
                .unwrap_or(wgpu_types::CommandBufferDescriptor::default()),
            None,
        );
        // dropping the label.
        // TODO: reconsider when implementing real labels.
        let err = err.map(|(_label, err)| err);
        error_handler.handle_possible_error(err);
        Ok(self.table.push(Owned::new(self.instance, command_buffer))?)
    }

    fn begin_compute_pass(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        descriptor: Option<webgpu::GpuComputePassDescriptor>,
    ) -> wasmtime::Result<Resource<webgpu::GpuComputePassEncoder>> {
        let command_encoder = self.table.get(&command_encoder)?;
        let command_encoder_id = *command_encoder.command_encoder_id;
        let error_handler = Arc::clone(&command_encoder.error_handler);
        let (compute_pass, err) = self.instance.command_encoder_begin_compute_pass(
            command_encoder_id,
            // can't use to_core because timestamp_writes is Option<&x>.
            &wgpu_core::command::ComputePassDescriptor {
                // TODO: can we get rid of the clone here?
                label: descriptor
                    .as_ref()
                    .and_then(|d| d.label.clone().map(|l| l.into())),
                timestamp_writes: descriptor
                    .and_then(|d| d.timestamp_writes.map(|tw| tw.to_core(self.table))),
            },
        );
        error_handler.handle_possible_error(err);
        Ok(self.table.push(ComputePassEncoder::new(compute_pass))?)
    }

    fn copy_buffer_to_buffer(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        source: Resource<webgpu::GpuBuffer>,
        source_offset: Option<webgpu::GpuSize64>,
        destination: Resource<webgpu::GpuBuffer>,
        destination_offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let command_encoder = *self.table.get(&command_encoder)?.command_encoder_id;
        let source = *self.table.get(&source)?.buffer_id;
        let destination = *self.table.get(&destination)?.buffer_id;
        // https://www.w3.org/TR/webgpu/#dom-gpucommandencoder-copybuffertobuffer
        // Note: wasi:webgpu uses `option` for offsets in lieu of the shorthand overload
        self.instance.command_encoder_copy_buffer_to_buffer(
            command_encoder,
            source,
            source_offset.unwrap_or(0),
            destination,
            destination_offset.unwrap_or(0),
            size,
        )?;
        Ok(())
    }

    fn copy_buffer_to_texture(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        source: webgpu::GpuTexelCopyBufferInfo,
        destination: webgpu::GpuTexelCopyTextureInfo,
        copy_size: webgpu::GpuExtent3D,
    ) -> wasmtime::Result<()> {
        let command_encoder = *self.table.get(&command_encoder)?.command_encoder_id;
        self.instance.command_encoder_copy_buffer_to_texture(
            command_encoder,
            &source.to_core(self.table),
            &destination.to_core(self.table),
            &copy_size.to_core(self.table),
        )?;
        Ok(())
    }

    fn copy_texture_to_buffer(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        source: webgpu::GpuTexelCopyTextureInfo,
        destination: webgpu::GpuTexelCopyBufferInfo,
        copy_size: webgpu::GpuExtent3D,
    ) -> wasmtime::Result<()> {
        let command_encoder = *self.table.get(&command_encoder)?.command_encoder_id;
        self.instance.command_encoder_copy_texture_to_buffer(
            command_encoder,
            &source.to_core(self.table),
            &destination.to_core(self.table),
            &copy_size.to_core(self.table),
        )?;
        Ok(())
    }

    fn copy_texture_to_texture(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        source: webgpu::GpuTexelCopyTextureInfo,
        destination: webgpu::GpuTexelCopyTextureInfo,
        copy_size: webgpu::GpuExtent3D,
    ) -> wasmtime::Result<()> {
        let command_encoder = *self.table.get(&command_encoder)?.command_encoder_id;
        self.instance.command_encoder_copy_texture_to_texture(
            command_encoder,
            &source.to_core(self.table),
            &destination.to_core(self.table),
            &copy_size.to_core(self.table),
        )?;
        Ok(())
    }

    fn clear_buffer(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        buffer: Resource<webgpu::GpuBuffer>,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let buffer_id = *self.table.get(&buffer)?.buffer_id;
        let command_encoder = *self.table.get(&command_encoder)?.command_encoder_id;
        // https://www.w3.org/TR/webgpu/#gpucommandencoder
        self.instance.command_encoder_clear_buffer(
            command_encoder,
            buffer_id,
            offset.unwrap_or(0),
            size,
        )?;
        Ok(())
    }

    fn resolve_query_set(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        query_set: Resource<webgpu::GpuQuerySet>,
        first_query: webgpu::GpuSize32,
        query_count: webgpu::GpuSize32,
        destination: Resource<webgpu::GpuBuffer>,
        destination_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let query_set_id = *self.table.get(&query_set)?.query_set_id;
        let destination = *self.table.get(&destination)?.buffer_id;
        let command_encoder = *self.table.get(&command_encoder)?.command_encoder_id;
        self.instance.command_encoder_resolve_query_set(
            command_encoder,
            query_set_id,
            first_query,
            query_count,
            destination,
            destination_offset,
        )?;
        Ok(())
    }

    fn label(&mut self, command_encoder: Resource<CommandEncoder>) -> wasmtime::Result<String> {
        let _command_encoder = self.table.get(&command_encoder)?;
        // TODO: return real label
        Ok(String::new())
    }

    fn set_label(
        &mut self,
        _self_: Resource<CommandEncoder>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-command-encoder.set-label")
    }

    fn push_debug_group(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        group_label: String,
    ) -> wasmtime::Result<()> {
        let command_encoder = *self.table.get(&command_encoder)?.command_encoder_id;
        self.instance
            .command_encoder_push_debug_group(command_encoder, &group_label)?;
        Ok(())
    }

    fn pop_debug_group(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
    ) -> wasmtime::Result<()> {
        let command_encoder = *self.table.get(&command_encoder)?.command_encoder_id;
        self.instance
            .command_encoder_pop_debug_group(command_encoder)?;
        Ok(())
    }

    fn insert_debug_marker(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        marker_label: String,
    ) -> wasmtime::Result<()> {
        let command_encoder = *self.table.get(&command_encoder)?.command_encoder_id;
        self.instance
            .command_encoder_insert_debug_marker(command_encoder, &marker_label)?;
        Ok(())
    }

    fn drop(&mut self, command_encoder: Resource<CommandEncoder>) -> wasmtime::Result<()> {
        self.table.delete(command_encoder)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuRenderPassEncoder for WasiWebGpuCtx<'a> {
    fn set_pipeline(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        pipeline: Resource<webgpu::GpuRenderPipeline>,
    ) -> wasmtime::Result<()> {
        let pipeline_id = *self.table.get(&pipeline)?.render_pipeline_id;
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .render_pass_set_pipeline(render_pass, pipeline_id)?;
        Ok(())
    }

    fn draw(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        vertex_count: webgpu::GpuSize32,
        instance_count: Option<webgpu::GpuSize32>,
        first_vertex: Option<webgpu::GpuSize32>,
        first_instance: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        self.instance.render_pass_draw(
            render_pass,
            vertex_count,
            instance_count.unwrap_or(1),
            first_vertex.unwrap_or(0),
            first_instance.unwrap_or(0),
        )?;
        Ok(())
    }

    fn end(&mut self, render_pass: Resource<RenderPassEncoder>) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let mut render_pass = render_pass.take().ok_or_else(encoder_ended)?;
        self.instance.render_pass_end(&mut render_pass)?;
        Ok(())
    }

    fn set_viewport(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        min_depth: f32,
        max_depth: f32,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance.render_pass_set_viewport(
            render_pass,
            x,
            y,
            width,
            height,
            min_depth,
            max_depth,
        )?;
        Ok(())
    }

    fn set_scissor_rect(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        x: webgpu::GpuIntegerCoordinate,
        y: webgpu::GpuIntegerCoordinate,
        width: webgpu::GpuIntegerCoordinate,
        height: webgpu::GpuIntegerCoordinate,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .render_pass_set_scissor_rect(render_pass, x, y, width, height)?;
        Ok(())
    }

    fn set_blend_constant(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        color: webgpu::GpuColor,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .render_pass_set_blend_constant(render_pass, color.into())?;
        Ok(())
    }

    fn set_stencil_reference(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        reference: webgpu::GpuStencilValue,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .render_pass_set_stencil_reference(render_pass, reference)?;
        Ok(())
    }

    fn begin_occlusion_query(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        query_index: webgpu::GpuSize32,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .render_pass_begin_occlusion_query(render_pass, query_index)?;
        Ok(())
    }

    fn end_occlusion_query(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance.render_pass_end_occlusion_query(render_pass)?;
        Ok(())
    }

    fn execute_bundles(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        bundles: Vec<Resource<webgpu::GpuRenderBundle>>,
    ) -> wasmtime::Result<()> {
        let render_bundle_ids = bundles
            .iter()
            .map(|bundle| self.table.get(bundle).map(|id| **id))
            .collect::<Result<Vec<_>, _>>()?;
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .render_pass_execute_bundles(render_pass, &render_bundle_ids)?;
        Ok(())
    }

    fn label(&mut self, _self_: Resource<RenderPassEncoder>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-render-pass-encoder.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<RenderPassEncoder>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-render-pass-encoder.set-label")
    }

    fn push_debug_group(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        group_label: String,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .render_pass_push_debug_group(render_pass, &group_label, 0)?;
        Ok(())
    }

    fn pop_debug_group(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance.render_pass_pop_debug_group(render_pass)?;
        Ok(())
    }

    fn insert_debug_marker(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        marker_label: String,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .render_pass_insert_debug_marker(render_pass, &marker_label, 0)?;
        Ok(())
    }

    fn set_bind_group(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        index: webgpu::GpuIndex32,
        bind_group: Option<Resource<webgpu::GpuBindGroup>>,
        dynamic_offsets_data: Option<Vec<webgpu::GpuBufferDynamicOffset>>,
        dynamic_offsets_data_start: Option<webgpu::GpuSize64>,
        dynamic_offsets_data_length: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<Result<(), webgpu::SetBindGroupError>> {
        let bind_group = bind_group
            .map(|bind_group| self.table.get(&bind_group).map(|id| **id))
            .transpose()?;
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        // https://www.w3.org/TR/webgpu/#programmable-passes
        let dynamic_offsets = match dynamic_offsets(
            dynamic_offsets_data.as_deref(),
            dynamic_offsets_data_start,
            dynamic_offsets_data_length,
        ) {
            Ok(dynamic_offsets) => dynamic_offsets,
            Err(e) => return Ok(Err(e)),
        };

        self.instance.render_pass_set_bind_group(
            render_pass,
            index,
            bind_group,
            dynamic_offsets,
        )?;
        Ok(Ok(()))
    }

    fn set_index_buffer(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        buffer: Resource<webgpu::GpuBuffer>,
        index_format: webgpu::GpuIndexFormat,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let buffer_id = *self.table.get(&buffer)?.buffer_id;
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance.render_pass_set_index_buffer(
            render_pass,
            buffer_id,
            index_format.into(),
            // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
            offset.unwrap_or(0),
            // TODO: wgpu-core can't yet express a size of 0 (an empty binding). Fixed upstream in https://github.com/gfx-rs/wgpu/pull/9848, should be fixed in the next release.
            match size {
                Some(size) => Some(NonZeroU64::new(size).ok_or_else(|| {
                    wasmtime::Error::msg("a buffer binding size of 0 is not supported yet")
                })?),
                None => None,
            },
        )?;
        Ok(())
    }

    fn set_vertex_buffer(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        slot: webgpu::GpuIndex32,
        buffer: Option<Resource<webgpu::GpuBuffer>>,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let buffer_id = match buffer {
            Some(buffer) => Some(*self.table.get(&buffer)?.buffer_id),
            None => None,
        };
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance.render_pass_set_vertex_buffer(
            render_pass,
            slot,
            buffer_id,
            // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
            offset.unwrap_or(0),
            // TODO: wgpu-core can't yet express a size of 0 (an empty binding). Fixed upstream in https://github.com/gfx-rs/wgpu/pull/9848, should be fixed in the next release.
            match size {
                Some(size) => Some(NonZeroU64::new(size).ok_or_else(|| {
                    wasmtime::Error::msg("a buffer binding size of 0 is not supported yet")
                })?),
                None => None,
            },
        )?;
        Ok(())
    }

    fn draw_indexed(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        index_count: webgpu::GpuSize32,
        instance_count: Option<webgpu::GpuSize32>,
        first_index: Option<webgpu::GpuSize32>,
        base_vertex: Option<webgpu::GpuSignedOffset32>,
        first_instance: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<()> {
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance.render_pass_draw_indexed(
            render_pass,
            index_count,
            // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
            instance_count.unwrap_or(1),
            first_index.unwrap_or(0),
            base_vertex.unwrap_or(0),
            first_instance.unwrap_or(0),
        )?;
        Ok(())
    }

    fn draw_indirect(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = *self.table.get(&indirect_buffer)?.buffer_id;
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .render_pass_draw_indirect(render_pass, indirect_buffer, indirect_offset)?;
        Ok(())
    }

    fn draw_indexed_indirect(
        &mut self,
        render_pass: Resource<RenderPassEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = *self.table.get(&indirect_buffer)?.buffer_id;
        let mut render_pass = self.table.get_mut(&render_pass)?.lock();
        let render_pass = render_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance.render_pass_draw_indexed_indirect(
            render_pass,
            indirect_buffer,
            indirect_offset,
        )?;
        Ok(())
    }

    fn set_immediates(
        &mut self,
        _render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        _range_offset: u32,
        _data: Vec<u8>,
        _data_offset: Option<u64>,
        _data_size: Option<u64>,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-render-pass-encoder.set-immediates")
    }

    fn drop(&mut self, render_pass: Resource<RenderPassEncoder>) -> wasmtime::Result<()> {
        self.table.delete(render_pass)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuUncapturedErrorEvent for WasiWebGpuCtx<'a> {
    // fn new(
    //     &mut self,
    //     _type_: String,
    //     _gpu_uncaptured_error_event_init_dict: webgpu::GpuUncapturedErrorEventInit,
    // ) -> Resource<webgpu::GpuUncapturedErrorEvent> {
    //     bail!("TODO:")
    // }

    fn error(
        &mut self,
        _self_: Resource<webgpu::GpuUncapturedErrorEvent>,
    ) -> wasmtime::Result<Resource<webgpu::GpuError>> {
        bail!("TODO: gpu-uncaptured-error-event.error")
    }

    fn drop(&mut self, _error: Resource<webgpu::GpuUncapturedErrorEvent>) -> wasmtime::Result<()> {
        bail!("TODO: gpu-uncaptured-error-event.drop")
    }
}
// impl<'a> webgpu::HostGpuInternalError for WasiWebGpu<'a> {
//     fn new(&mut self, _message: String) -> Resource<webgpu::GpuInternalError> {
//         bail!("TODO:")
//     }

//     fn message(&mut self, _self_: Resource<webgpu::GpuInternalError>) -> String {
//         bail!("TODO:")
//     }

//     fn drop(&mut self, error: Resource<webgpu::GpuInternalError>) -> wasmtime::Result<()> {
//         self.table.delete(error)?;
//         Ok(())
//     }
// }
// impl<'a> webgpu::HostGpuOutOfMemoryError for WasiWebGpu<'a> {
//     fn new(&mut self, _message: String) -> Resource<webgpu::GpuOutOfMemoryError> {
//         bail!("TODO:")
//     }

//     fn message(&mut self, _self_: Resource<webgpu::GpuOutOfMemoryError>) -> String {
//         bail!("TODO:")
//     }

//     fn drop(&mut self, error: Resource<webgpu::GpuOutOfMemoryError>) -> wasmtime::Result<()> {
//         self.table.delete(error)?;
//         Ok(())
//     }
// }
// impl<'a> webgpu::HostGpuValidationError for WasiWebGpu<'a> {
//     fn new(&mut self, _message: String) -> Resource<webgpu::GpuValidationError> {
//         bail!("TODO:")
//     }

//     fn message(&mut self, _self_: Resource<webgpu::GpuValidationError>) -> String {
//         bail!("TODO:")
//     }

//     fn drop(&mut self, error: Resource<webgpu::GpuValidationError>) -> wasmtime::Result<()> {
//         self.table.delete(error)?;
//         Ok(())
//     }
// }
impl<'a> webgpu::HostGpuError for WasiWebGpuCtx<'a> {
    fn message(&mut self, error: Resource<webgpu::GpuError>) -> wasmtime::Result<String> {
        let error = self.table.get(&error)?;
        Ok(error.message.clone())
    }

    fn kind(
        &mut self,
        error: Resource<webgpu::GpuError>,
    ) -> wasmtime::Result<webgpu::GpuErrorKind> {
        let error = self.table.get(&error)?;
        Ok(error.kind)
    }

    fn drop(&mut self, _error: Resource<webgpu::GpuError>) -> wasmtime::Result<()> {
        self.table.delete(_error)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuDeviceLostInfo for WasiWebGpuCtx<'a> {
    fn reason(
        &mut self,
        info: Resource<webgpu::GpuDeviceLostInfo>,
    ) -> wasmtime::Result<webgpu::GpuDeviceLostReason> {
        Ok(self.table.get(&info)?.reason)
    }

    fn message(&mut self, info: Resource<webgpu::GpuDeviceLostInfo>) -> wasmtime::Result<String> {
        Ok(self.table.get(&info)?.message.clone())
    }

    fn drop(&mut self, info: Resource<webgpu::GpuDeviceLostInfo>) -> wasmtime::Result<()> {
        self.table.delete(info)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuCanvasContext for WasiWebGpuCtx<'a> {
    fn configure(
        &mut self,
        _self_: Resource<webgpu::GpuCanvasContext>,
        _configuration: webgpu::GpuCanvasConfiguration,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-canvas-context.configure")
    }

    fn get_configuration(
        &mut self,
        _self_: Resource<webgpu::GpuCanvasContext>,
    ) -> wasmtime::Result<Option<webgpu::GpuCanvasConfigurationOwned>> {
        bail!("TODO: gpu-canvas-context.get-configuration")
    }

    fn unconfigure(&mut self, _self_: Resource<webgpu::GpuCanvasContext>) -> wasmtime::Result<()> {
        bail!("TODO: gpu-canvas-context.unconfigure")
    }

    fn get_current_texture(
        &mut self,
        _self_: Resource<webgpu::GpuCanvasContext>,
    ) -> wasmtime::Result<Resource<webgpu::GpuTexture>> {
        bail!("TODO: gpu-canvas-context.get-current-texture")
    }

    fn drop(&mut self, _rep: Resource<webgpu::GpuCanvasContext>) -> wasmtime::Result<()> {
        bail!("TODO: gpu-canvas-context.drop")
    }
}
impl<'a> webgpu::HostGpuRenderBundle for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<webgpu::GpuRenderBundle>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-render-bundle.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuRenderBundle>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-render-bundle.set-label")
    }

    fn drop(&mut self, _bundle: Resource<webgpu::GpuRenderBundle>) -> wasmtime::Result<()> {
        self.table.delete(_bundle)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuComputePassEncoder for WasiWebGpuCtx<'a> {
    fn set_pipeline(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        pipeline: Resource<webgpu::GpuComputePipeline>,
    ) -> wasmtime::Result<()> {
        let pipeline = *self.table.get(&pipeline)?.compute_pipeline_id;
        let mut compute_pass = self.table.get_mut(&compute_pass)?.lock();
        let compute_pass = compute_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .compute_pass_set_pipeline(compute_pass, pipeline)?;
        Ok(())
    }

    fn dispatch_workgroups(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        workgroup_count_x: webgpu::GpuSize32,
        workgroup_count_y: Option<webgpu::GpuSize32>,
        workgroup_count_z: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<()> {
        let mut compute_pass = self.table.get_mut(&compute_pass)?.lock();
        let compute_pass = compute_pass.as_mut().ok_or_else(encoder_ended)?;
        // https://www.w3.org/TR/webgpu/#gpucomputepassencoder
        self.instance.compute_pass_dispatch_workgroups(
            compute_pass,
            workgroup_count_x,
            workgroup_count_y.unwrap_or(1),
            workgroup_count_z.unwrap_or(1),
        )?;
        Ok(())
    }

    fn dispatch_workgroups_indirect(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = *self.table.get(&indirect_buffer)?.buffer_id;
        let mut compute_pass = self.table.get_mut(&compute_pass)?.lock();
        let compute_pass = compute_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance.compute_pass_dispatch_workgroups_indirect(
            compute_pass,
            indirect_buffer,
            indirect_offset,
        )?;
        Ok(())
    }

    fn end(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
    ) -> wasmtime::Result<()> {
        let mut compute_pass = self.table.get_mut(&compute_pass)?.lock();
        let mut compute_pass = compute_pass.take().ok_or_else(encoder_ended)?;
        self.instance.compute_pass_end(&mut compute_pass)?;
        Ok(())
    }

    fn label(
        &mut self,
        _self_: Resource<webgpu::GpuComputePassEncoder>,
    ) -> wasmtime::Result<String> {
        bail!("TODO: gpu-compute-pass-encoder.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuComputePassEncoder>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-compute-pass-encoder.set-label")
    }

    fn push_debug_group(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        group_label: String,
    ) -> wasmtime::Result<()> {
        let mut compute_pass = self.table.get_mut(&compute_pass)?.lock();
        let compute_pass = compute_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .compute_pass_push_debug_group(compute_pass, &group_label, 0)?;
        Ok(())
    }

    fn pop_debug_group(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
    ) -> wasmtime::Result<()> {
        let mut compute_pass = self.table.get_mut(&compute_pass)?.lock();
        let compute_pass = compute_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance.compute_pass_pop_debug_group(compute_pass)?;
        Ok(())
    }

    fn insert_debug_marker(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        label: String,
    ) -> wasmtime::Result<()> {
        let mut compute_pass = self.table.get_mut(&compute_pass)?.lock();
        let compute_pass = compute_pass.as_mut().ok_or_else(encoder_ended)?;
        self.instance
            .compute_pass_insert_debug_marker(compute_pass, &label, 0)?;
        Ok(())
    }

    fn set_bind_group(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        index: webgpu::GpuIndex32,
        bind_group: Option<Resource<webgpu::GpuBindGroup>>,
        dynamic_offsets_data: Option<Vec<webgpu::GpuBufferDynamicOffset>>,
        dynamic_offsets_data_start: Option<webgpu::GpuSize64>,
        dynamic_offsets_data_length: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<Result<(), webgpu::SetBindGroupError>> {
        let bind_group = bind_group
            .map(|bind_group| self.table.get(&bind_group).map(|id| **id))
            .transpose()?;
        let mut compute_pass = self.table.get_mut(&compute_pass)?.lock();
        let compute_pass = compute_pass.as_mut().ok_or_else(encoder_ended)?;
        // https://www.w3.org/TR/webgpu/#programmable-passes

        let dynamic_offsets = match dynamic_offsets(
            dynamic_offsets_data.as_deref(),
            dynamic_offsets_data_start,
            dynamic_offsets_data_length,
        ) {
            Ok(dynamic_offsets) => dynamic_offsets,
            Err(e) => return Ok(Err(e)),
        };

        self.instance.compute_pass_set_bind_group(
            compute_pass,
            index,
            bind_group,
            dynamic_offsets,
        )?;
        Ok(Ok(()))
    }

    fn set_immediates(
        &mut self,
        _render_pass: Resource<webgpu::GpuComputePassEncoder>,
        _range_offset: u32,
        _data: Vec<u8>,
        _data_offset: Option<u64>,
        _data_size: Option<u64>,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-compute-pass-encoder.set-immediates")
    }

    fn drop(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
    ) -> wasmtime::Result<()> {
        self.table.delete(compute_pass)?;
        Ok(())
    }
}
// impl<'a> webgpu::HostGpuPipelineError for WasiWebGpu<'a> {
//     fn new(
//         &mut self,
//         _message: Option<String>,
//         _options: webgpu::GpuPipelineErrorInit,
//     ) -> Resource<webgpu::GpuPipelineError> {
//         bail!("TODO:")
//     }

//     fn reason(
//         &mut self,
//         _self_: Resource<webgpu::GpuPipelineError>,
//     ) -> webgpu::GpuPipelineErrorReason {
//         bail!("TODO:")
//     }

//     fn drop(&mut self, error: Resource<webgpu::GpuPipelineError>) -> wasmtime::Result<()> {
//         self.table.delete(error)?;
//         Ok(())
//     }
// }
impl<'a> webgpu::HostGpuCompilationMessage for WasiWebGpuCtx<'a> {
    fn message(
        &mut self,
        message: Resource<webgpu::GpuCompilationMessage>,
    ) -> wasmtime::Result<String> {
        Ok(self.table.get(&message)?.message.clone())
    }

    fn type_(
        &mut self,
        _message: Resource<webgpu::GpuCompilationMessage>,
    ) -> wasmtime::Result<webgpu::GpuCompilationMessageType> {
        // wgpu-core only reports errors, not warnings or info.
        Ok(webgpu::GpuCompilationMessageType::Error)
    }

    fn line_num(
        &mut self,
        message: Resource<webgpu::GpuCompilationMessage>,
    ) -> wasmtime::Result<u64> {
        Ok(self.table.get(&message)?.line_num)
    }

    fn line_pos(
        &mut self,
        message: Resource<webgpu::GpuCompilationMessage>,
    ) -> wasmtime::Result<u64> {
        Ok(self.table.get(&message)?.line_pos)
    }

    fn offset(
        &mut self,
        message: Resource<webgpu::GpuCompilationMessage>,
    ) -> wasmtime::Result<u64> {
        Ok(self.table.get(&message)?.offset)
    }

    fn length(
        &mut self,
        message: Resource<webgpu::GpuCompilationMessage>,
    ) -> wasmtime::Result<u64> {
        Ok(self.table.get(&message)?.length)
    }

    fn drop(&mut self, message: Resource<webgpu::GpuCompilationMessage>) -> wasmtime::Result<()> {
        self.table.delete(message)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuCompilationInfo for WasiWebGpuCtx<'a> {
    fn messages(
        &mut self,
        info: Resource<webgpu::GpuCompilationInfo>,
    ) -> wasmtime::Result<Vec<Resource<webgpu::GpuCompilationMessage>>> {
        let messages = Arc::clone(&self.table.get(&info)?.messages);
        messages
            .iter()
            .map(|message| Ok(self.table.push(message.clone())?))
            .collect()
    }

    fn drop(&mut self, info: Resource<webgpu::GpuCompilationInfo>) -> wasmtime::Result<()> {
        self.table.delete(info)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuQuerySet for WasiWebGpuCtx<'a> {
    fn destroy(&mut self, query_set: Resource<webgpu::GpuQuerySet>) -> wasmtime::Result<()> {
        let query_set_id = *self.table.get(&query_set)?.query_set_id;
        self.instance.query_set_destroy(query_set_id);
        Ok(())
    }

    fn type_(
        &mut self,
        query_set: Resource<webgpu::GpuQuerySet>,
    ) -> wasmtime::Result<webgpu::GpuQueryType> {
        Ok(self.table.get(&query_set)?.type_)
    }

    fn count(
        &mut self,
        query_set: Resource<webgpu::GpuQuerySet>,
    ) -> wasmtime::Result<webgpu::GpuSize32Out> {
        Ok(self.table.get(&query_set)?.count)
    }

    fn label(&mut self, _self_: Resource<webgpu::GpuQuerySet>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-query-set.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuQuerySet>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-query-set.set-label")
    }

    fn drop(&mut self, _query_set: Resource<webgpu::GpuQuerySet>) -> wasmtime::Result<()> {
        self.table.delete(_query_set)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuRenderBundleEncoder for WasiWebGpuCtx<'a> {
    fn finish(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        descriptor: Option<webgpu::GpuRenderBundleDescriptor>,
    ) -> wasmtime::Result<Resource<webgpu::GpuRenderBundle>> {
        let descriptor = descriptor
            .map(|d| d.to_core(self.table))
            .unwrap_or(wgpu_types::RenderBundleDescriptor::default());
        let mut bundle_encoder_lock = self.table.get_mut(&bundle_encoder)?.lock();
        let mut bundle_encoder = bundle_encoder_lock.take().ok_or_else(encoder_ended)?;
        drop(bundle_encoder_lock);
        let (render_bundle, err) = self.instance.render_bundle_encoder_finish(
            &mut bundle_encoder.render_bundle_encoder,
            &descriptor,
            None,
        );
        bundle_encoder.error_handler.handle_possible_error(err);
        Ok(self.table.push(Owned::new(self.instance, render_bundle))?)
    }

    fn label(
        &mut self,
        _self_: Resource<webgpu::GpuRenderBundleEncoder>,
    ) -> wasmtime::Result<String> {
        bail!("TODO: gpu-render-bundle-encoder.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuRenderBundleEncoder>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-render-bundle-encoder.set-label")
    }

    fn push_debug_group(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        group_label: String,
    ) -> wasmtime::Result<()> {
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        let result = self.instance.render_bundle_encoder_push_debug_group(
            &mut bundle_encoder.render_bundle_encoder,
            &group_label,
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn pop_debug_group(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
    ) -> wasmtime::Result<()> {
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        let result = self
            .instance
            .render_bundle_encoder_pop_debug_group(&mut bundle_encoder.render_bundle_encoder);
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn insert_debug_marker(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        marker_label: String,
    ) -> wasmtime::Result<()> {
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        let result = self.instance.render_bundle_encoder_insert_debug_marker(
            &mut bundle_encoder.render_bundle_encoder,
            &marker_label,
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn set_bind_group(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        index: webgpu::GpuIndex32,
        bind_group: Option<Resource<webgpu::GpuBindGroup>>,
        dynamic_offsets_data: Option<Vec<webgpu::GpuBufferDynamicOffset>>,
        dynamic_offsets_data_start: Option<webgpu::GpuSize64>,
        dynamic_offsets_data_length: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<Result<(), webgpu::SetBindGroupError>> {
        let bind_group_id = bind_group
            .map(|bind_group| self.table.get(&bind_group).map(|id| **id))
            .transpose()?;
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;

        // https://www.w3.org/TR/webgpu/#programmable-passes
        let dynamic_offsets = match dynamic_offsets(
            dynamic_offsets_data.as_deref(),
            dynamic_offsets_data_start,
            dynamic_offsets_data_length,
        ) {
            Ok(dynamic_offsets) => dynamic_offsets,
            Err(e) => return Ok(Err(e)),
        };

        let result = self.instance.render_bundle_encoder_set_bind_group(
            &mut bundle_encoder.render_bundle_encoder,
            index,
            bind_group_id,
            dynamic_offsets,
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(Ok(()))
    }

    fn set_pipeline(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        pipeline: Resource<RenderPipeline>,
    ) -> wasmtime::Result<()> {
        let pipeline = self.table.get(&pipeline)?;
        let pipeline_id = *pipeline.render_pipeline_id;
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        let result = self.instance.render_bundle_encoder_set_pipeline(
            &mut bundle_encoder.render_bundle_encoder,
            pipeline_id,
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn set_index_buffer(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        buffer: Resource<webgpu::GpuBuffer>,
        index_format: webgpu::GpuIndexFormat,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let buffer_id = *self.table.get(&buffer)?.buffer_id;
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        let result = self.instance.render_bundle_encoder_set_index_buffer(
            &mut bundle_encoder.render_bundle_encoder,
            buffer_id,
            index_format.into(),
            offset.unwrap_or(0),
            // TODO: wgpu-core can't yet express a size of 0 (an empty binding). Fixed upstream in https://github.com/gfx-rs/wgpu/pull/9848, should be fixed in the next release.
            match size {
                Some(size) => Some(NonZeroU64::new(size).ok_or_else(|| {
                    wasmtime::Error::msg("a buffer binding size of 0 is not supported yet")
                })?),
                None => None,
            },
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn set_vertex_buffer(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        slot: webgpu::GpuIndex32,
        buffer: Option<Resource<webgpu::GpuBuffer>>,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let buffer_id = match buffer {
            Some(buffer) => Some(*self.table.get(&buffer)?.buffer_id),
            None => None,
        };
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        let result = self.instance.render_bundle_encoder_set_vertex_buffer(
            &mut bundle_encoder.render_bundle_encoder,
            slot,
            buffer_id,
            offset.unwrap_or(0),
            // TODO: wgpu-core can't yet express a size of 0 (an empty binding). Fixed upstream in https://github.com/gfx-rs/wgpu/pull/9848, should be fixed in the next release.
            match size {
                Some(size) => Some(NonZeroU64::new(size).ok_or_else(|| {
                    wasmtime::Error::msg("a buffer binding size of 0 is not supported yet")
                })?),
                None => None,
            },
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn draw(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        vertex_count: webgpu::GpuSize32,
        instance_count: Option<webgpu::GpuSize32>,
        first_vertex: Option<webgpu::GpuSize32>,
        first_instance: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<()> {
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        let result = self.instance.render_bundle_encoder_draw(
            &mut bundle_encoder.render_bundle_encoder,
            vertex_count,
            instance_count.unwrap_or(1),
            first_vertex.unwrap_or(0),
            first_instance.unwrap_or(0),
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn draw_indexed(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        index_count: webgpu::GpuSize32,
        instance_count: Option<webgpu::GpuSize32>,
        first_index: Option<webgpu::GpuSize32>,
        base_vertex: Option<webgpu::GpuSignedOffset32>,
        first_instance: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<()> {
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        let result = self.instance.render_bundle_encoder_draw_indexed(
            &mut bundle_encoder.render_bundle_encoder,
            index_count,
            instance_count.unwrap_or(1),
            first_index.unwrap_or(0),
            base_vertex.unwrap_or(0),
            first_instance.unwrap_or(0),
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn draw_indirect(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = *self.table.get(&indirect_buffer)?.buffer_id;
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        let result = self.instance.render_bundle_encoder_draw_indirect(
            &mut bundle_encoder.render_bundle_encoder,
            indirect_buffer,
            indirect_offset,
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn draw_indexed_indirect(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = *self.table.get(&indirect_buffer)?.buffer_id;
        let mut bundle_encoder = self.table.get_mut(&bundle_encoder)?.lock();
        let bundle_encoder = bundle_encoder.as_mut().ok_or_else(encoder_ended)?;
        let result = self.instance.render_bundle_encoder_draw_indexed_indirect(
            &mut bundle_encoder.render_bundle_encoder,
            indirect_buffer,
            indirect_offset,
        );
        bundle_encoder
            .error_handler
            .handle_possible_error(result.err());
        Ok(())
    }

    fn set_immediates(
        &mut self,
        _render_pass: Resource<webgpu::GpuRenderBundleEncoder>,
        _range_offset: u32,
        _data: Vec<u8>,
        _data_offset: Option<u64>,
        _data_size: Option<u64>,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-render-bundle-encoder.set-immediates")
    }

    fn drop(&mut self, encoder: Resource<webgpu::GpuRenderBundleEncoder>) -> wasmtime::Result<()> {
        self.table.delete(encoder)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuComputePipeline for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<webgpu::GpuComputePipeline>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-compute-pipeline.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuComputePipeline>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-compute-pipeline.set-label")
    }

    fn get_bind_group_layout(
        &mut self,
        compute_pipeline: Resource<webgpu::GpuComputePipeline>,
        index: u32,
    ) -> wasmtime::Result<Resource<webgpu::GpuBindGroupLayout>> {
        let pipeline = self.table.get(&compute_pipeline)?;
        let pipeline_id = *pipeline.compute_pipeline_id;
        let error_handler = Arc::clone(&pipeline.error_handler);
        let (bind_group_layout, err) =
            self.instance
                .compute_pipeline_get_bind_group_layout(pipeline_id, index, None);
        error_handler.handle_possible_error(err);
        Ok(self
            .table
            .push(Owned::new(self.instance, bind_group_layout))?)
    }

    fn drop(&mut self, pipeline: Resource<webgpu::GpuComputePipeline>) -> wasmtime::Result<()> {
        self.table.delete(pipeline)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuBindGroup for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<webgpu::GpuBindGroup>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-bind-group.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuBindGroup>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-bind-group.set-label")
    }

    fn drop(&mut self, bind_group: Resource<webgpu::GpuBindGroup>) -> wasmtime::Result<()> {
        self.table.delete(bind_group)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuPipelineLayout for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<webgpu::GpuPipelineLayout>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-pipeline-layout.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuPipelineLayout>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-pipeline-layout.set-label")
    }

    fn drop(&mut self, layout: Resource<webgpu::GpuPipelineLayout>) -> wasmtime::Result<()> {
        self.table.delete(layout)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuBindGroupLayout for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<webgpu::GpuBindGroupLayout>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-bind-group-layout.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuBindGroupLayout>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-bind-group-layout.set-label")
    }

    fn drop(&mut self, layout: Resource<webgpu::GpuBindGroupLayout>) -> wasmtime::Result<()> {
        self.table.delete(layout)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuSampler for WasiWebGpuCtx<'a> {
    fn label(&mut self, _self_: Resource<webgpu::GpuSampler>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-sampler.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuSampler>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-sampler.set-label")
    }

    fn drop(&mut self, sampler: Resource<webgpu::GpuSampler>) -> wasmtime::Result<()> {
        self.table.delete(sampler)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuBuffer for WasiWebGpuCtx<'a> {
    fn size(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
    ) -> wasmtime::Result<webgpu::GpuSize64Out> {
        let buffer = self.table.get(&buffer)?;
        Ok(buffer.size)
    }

    fn usage(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
    ) -> wasmtime::Result<webgpu::GpuBufferUsage> {
        let buffer = self.table.get(&buffer)?;
        Ok(buffer.usage.try_into().unwrap())
    }

    fn map_state(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
    ) -> wasmtime::Result<webgpu::GpuBufferMapState> {
        let buffer = self.table.get(&buffer)?;
        Ok(buffer.map_state)
    }

    fn get_mapped_range_get_with_copy(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<Result<Vec<u8>, webgpu::GetMappedRangeError>> {
        let buffer = self.table.get(&buffer)?;
        // https://www.w3.org/TR/webgpu/#dom-gpubuffer-getmappedrange
        // From the spec:
        // > 2. If any of the following conditions are unsatisfied, throw an OperationError and return.
        // >  - this.[[mapping]] is not null.
        // >  - offset is a multiple of 8.
        // >  - rangeSize is a multiple of 4.
        // >  - offset ≥ this.[[mapping]].range[0].
        // >  - offset + rangeSize ≤ this.[[mapping]].range[1].
        // >  - [offset, offset + rangeSize) does not overlap another range in this.[[mapping]].views.
        let operation_error = |message: String| {
            Ok(Err(webgpu::GetMappedRangeError {
                kind: webgpu::GetMappedRangeErrorKind::OperationError,
                message,
            }))
        };
        if buffer.map_state != webgpu::GpuBufferMapState::Mapped {
            return operation_error("buffer is not mapped".to_string());
        }
        let (ptr, len) = match self.instance.buffer_get_mapped_range(
            *buffer.buffer_id,
            offset.unwrap_or(0),
            size,
        ) {
            Ok(range) => range,
            Err(e) => return operation_error(e.to_string()),
        };
        // The range is mapped into host memory, so its length fits in a `usize`.
        let data = unsafe { slice::from_raw_parts(ptr.as_ptr(), len as usize) };
        Ok(Ok(data.to_vec()))
    }

    fn get_mapped_range_set_with_copy(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
        data: Vec<u8>,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<Result<(), webgpu::GetMappedRangeError>> {
        let buffer = self.table.get(&buffer)?;
        // https://www.w3.org/TR/webgpu/#dom-gpubuffer-getmappedrange
        // From the spec:
        // > 2. If any of the following conditions are unsatisfied, throw an OperationError and return.
        // >  - this.[[mapping]] is not null.
        // >  - offset is a multiple of 8.
        // >  - rangeSize is a multiple of 4.
        // >  - offset ≥ this.[[mapping]].range[0].
        // >  - offset + rangeSize ≤ this.[[mapping]].range[1].
        // >  - [offset, offset + rangeSize) does not overlap another range in this.[[mapping]].views.
        let operation_error = |message: String| {
            Ok(Err(webgpu::GetMappedRangeError {
                kind: webgpu::GetMappedRangeErrorKind::OperationError,
                message,
            }))
        };
        if buffer.map_state != webgpu::GpuBufferMapState::Mapped {
            return operation_error("buffer is not mapped".to_string());
        }
        let (ptr, len) = match self.instance.buffer_get_mapped_range(
            *buffer.buffer_id,
            offset.unwrap_or(0),
            size,
        ) {
            Ok(range) => range,
            Err(e) => return operation_error(e.to_string()),
        };
        // The range is mapped into host memory, so its length fits in a `usize`.
        let range = unsafe { slice::from_raw_parts_mut(ptr.as_ptr(), len as usize) };
        // Like `TypedArray.set` on the range: `data` fills its start, and a `RangeError` is thrown if it doesn't fit.
        // https://tc39.es/ecma262/#sec-settypedarrayfromtypedarray
        // From the spec:
        // > 14. If sourceLength + targetOffset > targetLength, throw a RangeError exception.
        let Some(range) = range.get_mut(..data.len()) else {
            return Ok(Err(webgpu::GetMappedRangeError {
                kind: webgpu::GetMappedRangeErrorKind::RangeError,
                message: format!(
                    "data length {} is longer than the mapped range length {len}",
                    data.len(),
                ),
            }));
        };
        range.copy_from_slice(&data);
        Ok(Ok(()))
    }

    fn unmap(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
    ) -> wasmtime::Result<Result<(), webgpu::UnmapError>> {
        let buffer = self.table.get_mut(&buffer)?;
        // https://www.w3.org/TR/webgpu/#dom-gpubuffer-unmap
        // From the spec:
        // > 2. If this.[[mapping]] is null:
        // >  1. Return.
        // So unmapping a buffer that isn't mapped does nothing.
        let _ = self.instance.buffer_unmap(*buffer.buffer_id);
        buffer.map_state = webgpu::GpuBufferMapState::Unmapped;
        Ok(Ok(()))
    }

    fn destroy(&mut self, buffer: Resource<webgpu::GpuBuffer>) -> wasmtime::Result<()> {
        let buffer = self.table.get_mut(&buffer)?;
        self.instance.buffer_destroy(*buffer.buffer_id);
        // https://www.w3.org/TR/webgpu/#dom-gpubuffer-destroy
        // From the spec:
        // > 1. Call this.unmap().
        // wgpu-core unmaps the buffer, aborting any pending map, but the map state is tracked here.
        buffer.map_state = webgpu::GpuBufferMapState::Unmapped;
        Ok(())
    }

    fn label(&mut self, _self_: Resource<webgpu::GpuBuffer>) -> wasmtime::Result<String> {
        bail!("TODO: gpu-buffer.label")
    }

    fn set_label(
        &mut self,
        _self_: Resource<webgpu::GpuBuffer>,
        _label: String,
    ) -> wasmtime::Result<()> {
        bail!("TODO: gpu-buffer.set-label")
    }

    fn drop(&mut self, buffer: Resource<webgpu::GpuBuffer>) -> wasmtime::Result<()> {
        self.table.delete(buffer)?;
        Ok(())
    }
}

impl<T: Send> webgpu::HostGpuBufferWithStore<T> for crate::HasWasiWebGpuCtx {
    async fn map_async(
        accessor: &Accessor<T, Self>,
        buffer: Resource<webgpu::GpuBuffer>,
        mode: webgpu::GpuMapMode,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<Result<(), webgpu::MapAsyncError>> {
        let operation_error = |message: String| webgpu::MapAsyncError {
            kind: webgpu::MapAsyncErrorKind::OperationError,
            message,
        };
        let abort_error = |message: String| webgpu::MapAsyncError {
            kind: webgpu::MapAsyncErrorKind::AbortError,
            message,
        };

        // https://www.w3.org/TR/webgpu/#gpubuffer
        let offset = offset.unwrap_or(0);

        let receiver = accessor.with(|mut access| -> wasmtime::Result<_> {
            let ctx = access.get();
            let buffer = ctx.table.get_mut(&buffer)?;
            // https://www.w3.org/TR/webgpu/#dom-gpubuffer-mapasync
            // From the spec:
            // > If any of the following conditions are unsatisfied:
            // >  - mode contains exactly one of READ or WRITE.
            // > Then:
            // >  1. Set deviceLost to false.
            // >  2. Issue the map failure steps on contentTimeline.
            // >  3. Generate a validation error.
            let mode = if mode == webgpu::GpuMapMode::READ {
                wgpu_core::device::HostMap::Read
            } else if mode == webgpu::GpuMapMode::WRITE {
                wgpu_core::device::HostMap::Write
            } else {
                // TODO: also generate a validation error.
                return Ok(Err(operation_error(
                    "map mode must contain exactly one of READ or WRITE".to_string(),
                )));
            };
            let (sender, receiver) = oneshot::channel();
            let op = wgpu_core::resource::BufferMapOperation {
                host: mode,
                callback: Some(Box::new(move |result| {
                    let _ = sender.send(result);
                })),
            };
            // If wgpu-core rejects the map right away, it also passes the error to the callback, so it's handled below with the rest.
            let pending = ctx
                .instance
                .buffer_map_async(*buffer.buffer_id, offset, size, op)
                .is_ok();
            if pending {
                buffer.map_state = webgpu::GpuBufferMapState::Pending;
                ctx.request_poll();
            }
            Ok(Ok((receiver, pending)))
        })?;
        let (receiver, pending) = match receiver {
            Ok(receiver) => receiver,
            Err(e) => return Ok(Err(e)),
        };
        let result = receiver.await;

        accessor.with(|mut access| -> wasmtime::Result<_> {
            let ctx = access.get();
            let buffer = ctx.table.get_mut(&buffer)?;
            Ok(match result {
                Ok(Ok(())) => {
                    buffer.map_state = webgpu::GpuBufferMapState::Mapped;
                    Ok(())
                }
                // https://www.w3.org/TR/webgpu/#dom-gpubuffer-mapasync
                // From the spec:
                // > If this.[[pending_map]] != p:
                // >  Note: The map has been cancelled by unmap().
                // `unmap` already reset the map state.
                Ok(Err(e @ wgpu_core::resource::BufferAccessError::MapAborted)) => {
                    Err(abort_error(e.to_string()))
                }
                // https://www.w3.org/TR/webgpu/#dom-gpubuffer-mapasync
                // From the spec:
                // > If any of the following conditions are unsatisfied:
                // >  - this must be valid.
                // > 1. Set deviceLost to true.
                // > ...
                // > If deviceLost:
                // >  Reject p with an AbortError.
                Ok(Err(
                    e @ (wgpu_core::resource::BufferAccessError::InvalidResource(_)
                    | wgpu_core::resource::BufferAccessError::Device(
                        wgpu_core::device::DeviceError::Lost,
                    )),
                )) => {
                    if pending {
                        buffer.map_state = webgpu::GpuBufferMapState::Unmapped;
                    }
                    Err(abort_error(e.to_string()))
                }
                // The callback was dropped without being called, so the map can't complete.
                Err(e) => {
                    if pending {
                        buffer.map_state = webgpu::GpuBufferMapState::Unmapped;
                    }
                    Err(abort_error(e.to_string()))
                }
                // https://www.w3.org/TR/webgpu/#dom-gpubuffer-mapasync
                // From the spec:
                // > Otherwise:
                // >  Reject p with an OperationError.
                Ok(Err(e)) => {
                    if pending {
                        buffer.map_state = webgpu::GpuBufferMapState::Unmapped;
                    }
                    let message = e.to_string();
                    buffer.error_handler.handle_possible_error(Some(e));
                    Err(operation_error(message))
                }
            })
        })
    }
}

impl<'a> webgpu::HostGpu for WasiWebGpuCtx<'a> {
    fn get_preferred_canvas_format(
        &mut self,
        _gpu: Resource<webgpu::Gpu>,
    ) -> wasmtime::Result<webgpu::GpuTextureFormat> {
        Ok(PREFERRED_CANVAS_FORMAT)
    }

    fn wgsl_language_features(
        &mut self,
        _self_: Resource<webgpu::Gpu>,
    ) -> wasmtime::Result<Resource<webgpu::WgslLanguageFeatures>> {
        Ok(self.table.push(WgslLanguageFeatures::new())?)
    }

    fn drop(&mut self, _gpu: Resource<webgpu::Gpu>) -> wasmtime::Result<()> {
        // not actually a resource in the table
        Ok(())
    }
}

impl<T: Send> webgpu::HostGpuWithStore<T> for crate::HasWasiWebGpuCtx {
    async fn request_adapter(
        accessor: &Accessor<T, Self>,
        _gpu: Resource<webgpu::Gpu>,
        options: Option<webgpu::GpuRequestAdapterOptions>,
    ) -> wasmtime::Result<Option<Resource<webgpu::GpuAdapter>>> {
        // From the spec:
        // > All of the requirements in the following steps must be met.
        // >  1. options.featureLevel must be a feature level string.
        // > If any are unmet:
        // >  1. Let adapter be null, issue the resolution steps on contentTimeline, and return.
        // > If options.featureLevel is "compatibility":
        // >  1. Set options.featureLevel to "compatibility" if the user agent chooses to support it, or "core" if not.
        // https://www.w3.org/TR/webgpu/#dom-gpu-requestadapter
        // wgpu has no compatibility mode, so "compatibility" is treated as "core".
        let feature_level = options.as_ref().and_then(|o| o.feature_level.as_deref());
        if !matches!(feature_level, None | Some("core" | "compatibility")) {
            return Ok(None);
        }

        accessor.with(|mut access: Access<'_, T, crate::HasWasiWebGpuCtx>| {
            let ctx = access.get();
            let apply_limit_buckets = ctx.options.apply_limit_buckets;

            let options = match options {
                Some(options) => {
                    wgpu_types::RequestAdapterOptions {
                        power_preference: options
                            .power_preference
                            .map(|pp| pp.into())
                            .unwrap_or(wgpu_types::PowerPreference::None),
                        // https://www.w3.org/TR/webgpu/#adapter-selection
                        force_fallback_adapter: options.force_fallback_adapter.unwrap_or(false),
                        apply_limit_buckets,
                        compatible_surface: None,
                    }
                }
                None => wgpu_types::RequestAdapterOptions {
                    apply_limit_buckets,
                    ..Default::default()
                },
            };

            let adapter = ctx
                .instance
                .request_adapter(&options, wgpu_types::Backends::all(), None);
            Ok(match adapter {
                Ok(adapter) => {
                    let adapter = Arc::new(Owned::new(ctx.instance, adapter));
                    let adapter = ctx.table.push(adapter).unwrap();
                    Some(adapter)
                }
                Err(wgpu_types::RequestAdapterError::NotFound { .. }) => {
                    log::warn!("GPU adapter not found");
                    None
                }
                Err(e) => {
                    bail!("Failed to get gpu adapter: {e:?}");
                }
            })
        })
    }
}

impl<'a> webgpu::HostGpuAdapterInfo for WasiWebGpuCtx<'a> {
    // The strings match what wgpu-native's wgpuAdapterGetInfo reports, so a
    // guest sees the same adapter a native webgpu.h program does.
    // keep an eye on https://github.com/gfx-rs/wgpu/issues/8649
    fn vendor(
        &mut self,
        adapter_info: Resource<webgpu::GpuAdapterInfo>,
    ) -> wasmtime::Result<String> {
        let adapter_info = self.table.get(&adapter_info)?;
        Ok(adapter_info.driver.clone())
    }

    fn architecture(
        &mut self,
        _adapter_info: Resource<webgpu::GpuAdapterInfo>,
    ) -> wasmtime::Result<String> {
        // TODO: implement real architecture
        Ok(String::new())
    }

    fn device(
        &mut self,
        adapter_info: Resource<webgpu::GpuAdapterInfo>,
    ) -> wasmtime::Result<String> {
        let adapter_info = self.table.get(&adapter_info)?;
        Ok(adapter_info.name.clone())
    }

    fn description(
        &mut self,
        adapter_info: Resource<webgpu::GpuAdapterInfo>,
    ) -> wasmtime::Result<String> {
        let adapter_info = self.table.get(&adapter_info)?;
        Ok(adapter_info.driver_info.clone())
    }

    fn subgroup_min_size(
        &mut self,
        adapter_info: Resource<webgpu::GpuAdapterInfo>,
    ) -> wasmtime::Result<u32> {
        let adapter_info = self.table.get(&adapter_info)?;
        Ok(adapter_info.subgroup_min_size)
    }

    fn subgroup_max_size(
        &mut self,
        adapter_info: Resource<webgpu::GpuAdapterInfo>,
    ) -> wasmtime::Result<u32> {
        let adapter_info = self.table.get(&adapter_info)?;
        Ok(adapter_info.subgroup_max_size)
    }

    fn is_fallback_adapter(
        &mut self,
        adapter_info: Resource<webgpu::GpuAdapterInfo>,
    ) -> wasmtime::Result<bool> {
        let adapter_info = self.table.get(&adapter_info)?;
        // wgpu in browser treats only cpu as fallback
        // https://github.com/gfx-rs/wgpu/blob/0d32f7e75604feeff976445576c234da377fa3df/wgpu/src/backend/webgpu.rs#L889-L893
        let is_fallback = match adapter_info.device_type {
            wgpu_types::DeviceType::IntegratedGpu
            | wgpu_types::DeviceType::DiscreteGpu
            | wgpu_types::DeviceType::VirtualGpu
            | wgpu_types::DeviceType::Other => false,
            wgpu_types::DeviceType::Cpu => true,
        };
        Ok(is_fallback)
    }

    fn drop(&mut self, info: Resource<webgpu::GpuAdapterInfo>) -> wasmtime::Result<()> {
        self.table.delete(info)?;
        Ok(())
    }
}
impl<'a> webgpu::HostWgslLanguageFeatures for WasiWebGpuCtx<'a> {
    fn has(
        &mut self,
        features: Resource<webgpu::WgslLanguageFeatures>,
        key: String,
    ) -> wasmtime::Result<bool> {
        let features = self.table.get(&features)?;
        Ok(features.has(&key))
    }

    fn drop(&mut self, features: Resource<webgpu::WgslLanguageFeatures>) -> wasmtime::Result<()> {
        self.table.delete(features)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuSupportedFeatures for WasiWebGpuCtx<'a> {
    fn has(
        &mut self,
        features: Resource<webgpu::GpuSupportedFeatures>,
        query: String,
    ) -> wasmtime::Result<bool> {
        let features = self.table.get(&features)?;
        // TODO: disable the ones not present in the wgpu yet.
        Ok(match query.as_str() {
            "core-features-and-limits" => {
                // TODO: enable once wgpu does
                // features.contains(wgpu_types::Features::CORE_FEATURES_AND_LIMITS)
                false
            }
            "depth-clip-control" => features.contains(wgpu_types::Features::DEPTH_CLIP_CONTROL),
            "depth32float-stencil8" => {
                features.contains(wgpu_types::Features::DEPTH32FLOAT_STENCIL8)
            }
            "texture-compression-bc" => {
                features.contains(wgpu_types::Features::TEXTURE_COMPRESSION_BC)
            }
            "texture-compression-bc-sliced-3d" => {
                features.contains(wgpu_types::Features::TEXTURE_COMPRESSION_BC_SLICED_3D)
            }
            "texture-compression-etc2" => {
                features.contains(wgpu_types::Features::TEXTURE_COMPRESSION_ETC2)
            }
            "texture-compression-astc" => {
                features.contains(wgpu_types::Features::TEXTURE_COMPRESSION_ASTC)
            }
            "texture-compression-astc-sliced-3d" => {
                features.contains(wgpu_types::Features::TEXTURE_COMPRESSION_ASTC_SLICED_3D)
            }
            "timestamp-query" => features.contains(wgpu_types::Features::TIMESTAMP_QUERY),
            "indirect-first-instance" => {
                features.contains(wgpu_types::Features::INDIRECT_FIRST_INSTANCE)
            }
            "shader-f16" => features.contains(wgpu_types::Features::SHADER_F16),
            "rg11b10ufloat-renderable" => {
                features.contains(wgpu_types::Features::RG11B10UFLOAT_RENDERABLE)
            }
            "bgra8unorm-storage" => features.contains(wgpu_types::Features::BGRA8UNORM_STORAGE),
            "float32-filterable" => features.contains(wgpu_types::Features::FLOAT32_FILTERABLE),
            "float32-blendable" => features.contains(wgpu_types::Features::FLOAT32_BLENDABLE),
            "clip-distances" => features.contains(wgpu_types::Features::CLIP_DISTANCES),
            "dual-source-blending" => features.contains(wgpu_types::Features::DUAL_SOURCE_BLENDING),
            "subgroups" => {
                // TODO: enable once wgpu does
                // features.contains(wgpu_types::Features::SUBGROUPS)
                false
            }
            "texture-formats-tier1" => {
                // TODO: enable once wgpu does
                // features.contains(wgpu_types::Features::TEXTURE_FORMATS_TIER1)
                false
            }
            "texture-formats-tier2" => {
                // TODO: enable once wgpu does
                // features.contains(wgpu_types::Features::TEXTURE_FORMATS_TIER2)
                false
            }
            "primitive-index" => features.contains(wgpu_types::Features::PRIMITIVE_INDEX),
            "texture-component-swizzle" => {
                // TODO: enable once wgpu does
                // features.contains(wgpu_types::Features::TEXTURE_COMPONENT_SWIZZLE)
                false
            }
            name => {
                log::warn!("unknown feature name: {}", name);
                false
            }
        })
    }

    fn drop(&mut self, features: Resource<webgpu::GpuSupportedFeatures>) -> wasmtime::Result<()> {
        self.table.delete(features)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuSupportedLimits for WasiWebGpuCtx<'a> {
    fn max_texture_dimension1_d(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_texture_dimension_1d)
    }

    fn max_texture_dimension2_d(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_texture_dimension_2d)
    }

    fn max_texture_dimension3_d(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_texture_dimension_3d)
    }

    fn max_texture_array_layers(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_texture_array_layers)
    }

    fn max_bind_groups(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_bind_groups)
    }

    fn max_bind_groups_plus_vertex_buffers(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_bind_groups_plus_vertex_buffers)
    }

    fn max_bindings_per_bind_group(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_bindings_per_bind_group)
    }

    fn max_dynamic_uniform_buffers_per_pipeline_layout(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_dynamic_uniform_buffers_per_pipeline_layout)
    }

    fn max_dynamic_storage_buffers_per_pipeline_layout(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_dynamic_storage_buffers_per_pipeline_layout)
    }

    fn max_sampled_textures_per_shader_stage(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_sampled_textures_per_shader_stage)
    }

    fn max_samplers_per_shader_stage(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_samplers_per_shader_stage)
    }

    fn max_storage_buffers_per_shader_stage(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_storage_buffers_per_shader_stage)
    }

    fn max_storage_textures_per_shader_stage(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_storage_textures_per_shader_stage)
    }

    fn max_uniform_buffers_per_shader_stage(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_uniform_buffers_per_shader_stage)
    }

    fn max_uniform_buffer_binding_size(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u64> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_uniform_buffer_binding_size)
    }

    fn max_storage_buffer_binding_size(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u64> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_storage_buffer_binding_size)
    }

    fn min_uniform_buffer_offset_alignment(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.min_uniform_buffer_offset_alignment)
    }

    fn min_storage_buffer_offset_alignment(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.min_storage_buffer_offset_alignment)
    }

    fn max_vertex_buffers(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_vertex_buffers)
    }

    fn max_buffer_size(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u64> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_buffer_size)
    }

    fn max_vertex_attributes(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_vertex_attributes)
    }

    fn max_vertex_buffer_array_stride(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_vertex_buffer_array_stride)
    }

    fn max_inter_stage_shader_variables(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_inter_stage_shader_variables)
    }

    fn max_color_attachments(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_color_attachments)
    }

    fn max_color_attachment_bytes_per_sample(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_color_attachment_bytes_per_sample)
    }

    fn max_compute_workgroup_storage_size(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_compute_workgroup_storage_size)
    }

    fn max_compute_invocations_per_workgroup(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_compute_invocations_per_workgroup)
    }

    fn max_compute_workgroup_size_x(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_compute_workgroup_size_x)
    }

    fn max_compute_workgroup_size_y(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_compute_workgroup_size_y)
    }

    fn max_compute_workgroup_size_z(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_compute_workgroup_size_z)
    }

    fn max_compute_workgroups_per_dimension(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_compute_workgroups_per_dimension)
    }

    fn max_immediate_size(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_immediate_size)
    }

    fn max_storage_buffers_in_vertex_stage(
        &mut self,
        _limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        // Not present in wgpu yet so rely on spec default
        // https://www.w3.org/TR/webgpu/#dom-supported-limits-maxstoragebuffersinvertexstage
        Ok(8)
        // TODO: take value from wgpu once implemented there
        // let limits = self.table().get(&limits)?;
        // Ok(limits.max_storage_buffers_in_vertex_stage)
    }

    fn max_storage_buffers_in_fragment_stage(
        &mut self,
        _limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        // Not present in wgpu yet so rely on spec default
        // https://www.w3.org/TR/webgpu/#dom-supported-limits-maxstoragebuffersinfragmentstage
        Ok(8)
        // TODO: take value from wgpu once implemented there
        // let limits = self.table().get(&limits)?;
        // Ok(limits.max_storage_buffers_in_fragment_stage)
    }

    fn max_storage_textures_in_vertex_stage(
        &mut self,
        _limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        // Not present in wgpu yet so rely on spec default
        // https://www.w3.org/TR/webgpu/#dom-supported-limits-maxstoragetexturesinvertexstage
        Ok(4)
        // TODO: take value from wgpu once implemented there
        // let limits = self.table().get(&limits)?;
        // Ok(limits.max_storage_textures_in_vertex_stage)
    }

    fn max_storage_textures_in_fragment_stage(
        &mut self,
        _limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        // Not present in wgpu yet so rely on spec default
        // https://www.w3.org/TR/webgpu/#dom-supported-limits-maxstoragetexturesinfragmentstage
        Ok(4)
        // TODO: take value from wgpu once implemented there
        // let limits = self.table().get(&limits)?;
        // Ok(limits.max_storage_textures_in_fragment_stage)
    }

    fn drop(&mut self, limits: Resource<webgpu::GpuSupportedLimits>) -> wasmtime::Result<()> {
        self.table.delete(limits)?;
        Ok(())
    }
}

// From the spec:
// > If pipeline creation fails, the returned Promise rejects with an GPUPipelineError. (A GPUError is not dispatched to the device.)
// https://www.w3.org/TR/webgpu/#dom-gpudevice-createcomputepipelineasync
fn create_pipeline_error<E: WebGpuError + fmt::Display>(
    error: Option<E>,
) -> Option<webgpu::CreatePipelineError> {
    let error = error?;
    let reason = match error.webgpu_error_type() {
        ErrorType::Validation => webgpu::GpuPipelineErrorReason::Validation,
        ErrorType::Internal => webgpu::GpuPipelineErrorReason::Internal,
        ErrorType::DeviceLost => {
            // From the spec:
            // > If pipeline is valid or this is lost:
            // >  1. Resolve promise with pipeline.
            return None;
        }
        ErrorType::OutOfMemory => {
            // spec has no out-of-memory reason, so treat as internal
            webgpu::GpuPipelineErrorReason::Internal
        }
    };
    Some(webgpu::CreatePipelineError {
        kind: webgpu::CreatePipelineErrorKind::GpuPipelineError(reason),
        message: error.to_string(),
    })
}

// The trap for a call on a pass or bundle encoder after `end` or `finish` has released it.
fn encoder_ended() -> wasmtime::Error {
    wasmtime::Error::msg("the encoder has already ended")
}

/// Selects the dynamic offsets that `set-bind-group` uses.
///
/// https://www.w3.org/TR/webgpu/#dom-gpubindingcommandsmixin-setbindgroup-index-bindgroup-dynamicoffsetsdata-dynamicoffsetsdatastart-dynamicoffsetsdatalength
/// From the spec:
/// > 1. If any of the following requirements are unmet, throw a RangeError and return.
/// >  - dynamicOffsetsDataStart must be ≥ 0.
/// >  - dynamicOffsetsDataStart + dynamicOffsetsDataLength must be ≤ dynamicOffsetsData.length.
///
/// `start` and `length` come from the guest, so they are converted and sliced with checked operations instead of panicking.
fn dynamic_offsets(
    data: Option<&[webgpu::GpuBufferDynamicOffset]>,
    start: Option<u64>,
    length: Option<u32>,
) -> Result<&[webgpu::GpuBufferDynamicOffset], webgpu::SetBindGroupError> {
    let data = data.unwrap_or(&[]);
    let offsets = usize::try_from(start.unwrap_or(0))
        .ok()
        .and_then(|start| data.get(start..))
        .and_then(|rest| match length {
            None => Some(rest),
            Some(length) => rest.get(..usize::try_from(length).ok()?),
        });
    offsets.ok_or_else(|| {
        let start = start.unwrap_or(0);
        webgpu::SetBindGroupError {
            kind: webgpu::SetBindGroupErrorKind::RangeError,
            message: match length {
                Some(length) => format!(
                    "dynamic-offsets-data-start {start} + dynamic-offsets-data-length {length} is out of range for dynamic-offsets-data of length {}",
                    data.len()
                ),
                None => format!(
                    "dynamic-offsets-data-start {start} is out of range for dynamic-offsets-data of length {}",
                    data.len()
                ),
            },
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_offsets_in_range() {
        let data = [0u32, 256, 512, 768];
        assert_eq!(
            dynamic_offsets(Some(&data[..]), None, None).unwrap(),
            &data[..]
        );
        assert_eq!(
            dynamic_offsets(Some(&data[..]), Some(1), Some(2)).unwrap(),
            &data[1..3]
        );
        assert_eq!(dynamic_offsets(None, None, None).unwrap(), &[] as &[u32]);
    }

    #[test]
    fn dynamic_offsets_out_of_range() {
        let data = [0u32, 256, 512, 768];
        for (start, length) in [
            (Some(5), None),
            (Some(2), Some(3)),
            (None, Some(5)),
            // Values that would overflow `start + length`, or truncate as `usize` on 32-bit hosts.
            (Some(u64::MAX), None),
            (Some(u64::MAX), Some(u32::MAX)),
            (Some(1 << 32), None),
        ] {
            match dynamic_offsets(Some(&data[..]), start, length) {
                Err(webgpu::SetBindGroupError {
                    kind: webgpu::SetBindGroupErrorKind::RangeError,
                    ..
                }) => {}
                other => panic!("expected a range error for {start:?}/{length:?}, got {other:?}"),
            }
        }
        assert!(dynamic_offsets(None, Some(1), None).is_err());
    }

    fn noop_device() -> (
        Arc<wgpu_core::global::Global>,
        wgpu_core::id::DeviceId,
        wgpu_core::id::QueueId,
    ) {
        let instance = Arc::new(wgpu_core::global::Global::new(
            "test",
            wgpu_types::InstanceDescriptor {
                backends: wgpu_types::Backends::NOOP,
                backend_options: wgpu_types::BackendOptions {
                    noop: wgpu_types::NoopBackendOptions::enabled(),
                    ..Default::default()
                },
                ..wgpu_types::InstanceDescriptor::new_without_display_handle()
            },
            None,
        ));
        let adapter = instance
            .request_adapter(
                &wgpu_types::RequestAdapterOptions::default(),
                wgpu_types::Backends::NOOP,
                None,
            )
            .unwrap();
        let (device, queue) = instance
            .adapter_request_device(
                adapter,
                &wgpu_types::DeviceDescriptor::default(),
                None,
                None,
            )
            .unwrap();
        (instance, device, queue)
    }

    #[test]
    fn destroying_a_device_resolves_lost_after_a_poll() {
        use futures::FutureExt;

        let (instance, device, _queue) = noop_device();
        let (on_lost, lost) = DeviceLost::new();
        instance.device_set_device_lost_closure(device, on_lost);

        instance.device_destroy(device);
        // wgpu only reports the loss from a poll, which is why `destroy` requests one.
        assert!(lost.wait().now_or_never().is_none());

        instance.poll_all_devices(false).unwrap();
        let info = lost
            .wait()
            .now_or_never()
            .expect("device should be lost after a poll");
        assert!(matches!(
            info.reason,
            webgpu::GpuDeviceLostReason::Destroyed
        ));
        assert_eq!(info.message, "");
    }

    #[test]
    fn mapped_range_on_an_unmapped_buffer_is_an_operation_error() {
        let (instance, device, _queue) = noop_device();
        let (buffer_id, err) = instance.device_create_buffer(
            device,
            &wgpu_types::BufferDescriptor {
                label: None,
                size: 16,
                usage: wgpu_types::BufferUsages::MAP_WRITE,
                mapped_at_creation: false,
            },
            None,
        );
        assert!(err.is_none(), "{err:?}");
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table
            .push(Buffer {
                buffer_id: Owned::new(&instance, buffer_id),
                size: 16,
                usage: wgpu_types::BufferUsages::MAP_WRITE,
                map_state: webgpu::GpuBufferMapState::Unmapped,
                error_handler: Arc::new(ErrorHandler::default()),
            })
            .unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let borrow = || Resource::<Buffer>::new_borrow(buffer.rep());

        let set = webgpu::HostGpuBuffer::get_mapped_range_set_with_copy(
            &mut ctx,
            borrow(),
            vec![0; 16],
            None,
            None,
        )
        .unwrap();
        assert!(
            matches!(
                set,
                Err(webgpu::GetMappedRangeError {
                    kind: webgpu::GetMappedRangeErrorKind::OperationError,
                    ..
                })
            ),
            "{set:?}"
        );
        let get =
            webgpu::HostGpuBuffer::get_mapped_range_get_with_copy(&mut ctx, borrow(), None, None)
                .unwrap();
        assert!(
            matches!(
                get,
                Err(webgpu::GetMappedRangeError {
                    kind: webgpu::GetMappedRangeErrorKind::OperationError,
                    ..
                })
            ),
            "{get:?}"
        );
    }

    #[test]
    fn using_an_ended_pass_traps() {
        let (instance, device, _queue) = noop_device();
        let (encoder, err) = instance.device_create_command_encoder(
            device,
            &wgpu_types::CommandEncoderDescriptor::default(),
            None,
        );
        assert!(err.is_none(), "{err:?}");
        let (pass, err) = instance.command_encoder_begin_compute_pass(
            encoder,
            &wgpu_core::command::ComputePassDescriptor {
                label: None,
                timestamp_writes: None,
            },
        );
        assert!(err.is_none(), "{err:?}");
        let mut table = wasmtime::component::ResourceTable::new();
        let pass = table.push(ComputePassEncoder::new(pass)).unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let borrow = || Resource::<ComputePassEncoder>::new_borrow(pass.rep());

        webgpu::HostGpuComputePassEncoder::end(&mut ctx, borrow()).unwrap();
        let err = webgpu::HostGpuComputePassEncoder::set_bind_group(
            &mut ctx,
            borrow(),
            0,
            None,
            None,
            None,
            None,
        )
        .unwrap_err();
        assert_eq!(err.to_string(), "the encoder has already ended");
        let err = webgpu::HostGpuComputePassEncoder::end(&mut ctx, borrow()).unwrap_err();
        assert_eq!(err.to_string(), "the encoder has already ended");
    }

    fn mapped_buffer(
        instance: &Arc<wgpu_core::global::Global>,
        device: wgpu_core::id::DeviceId,
        size: u64,
    ) -> Buffer {
        let usage = wgpu_types::BufferUsages::MAP_WRITE | wgpu_types::BufferUsages::COPY_SRC;
        let (buffer_id, err) = instance.device_create_buffer(
            device,
            &wgpu_types::BufferDescriptor {
                label: None,
                size,
                usage,
                mapped_at_creation: true,
            },
            None,
        );
        assert!(err.is_none(), "{err:?}");
        Buffer {
            buffer_id: Owned::new(instance, buffer_id),
            size,
            usage,
            map_state: webgpu::GpuBufferMapState::Mapped,
            error_handler: Arc::new(ErrorHandler::default()),
        }
    }

    #[test]
    fn unmap_never_fails() {
        let (instance, device, _queue) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table.push(mapped_buffer(&instance, device, 16)).unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let borrow = || Resource::<Buffer>::new_borrow(buffer.rep());

        webgpu::HostGpuBuffer::unmap(&mut ctx, borrow())
            .unwrap()
            .unwrap();
        // Already unmapped.
        webgpu::HostGpuBuffer::unmap(&mut ctx, borrow())
            .unwrap()
            .unwrap();

        // Mapped, then the device is destroyed.
        let buffer = ctx
            .table
            .push(mapped_buffer(&instance, device, 16))
            .unwrap();
        let borrow = || Resource::<Buffer>::new_borrow(buffer.rep());
        instance.device_destroy(device);
        webgpu::HostGpuBuffer::unmap(&mut ctx, borrow())
            .unwrap()
            .unwrap();
        assert_eq!(
            webgpu::HostGpuBuffer::map_state(&mut ctx, borrow()).unwrap(),
            webgpu::GpuBufferMapState::Unmapped
        );
    }

    #[test]
    fn destroy_unmaps() {
        let (instance, device, _queue) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table.push(mapped_buffer(&instance, device, 16)).unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let borrow = || Resource::<Buffer>::new_borrow(buffer.rep());

        webgpu::HostGpuBuffer::destroy(&mut ctx, borrow()).unwrap();
        assert_eq!(
            webgpu::HostGpuBuffer::map_state(&mut ctx, borrow()).unwrap(),
            webgpu::GpuBufferMapState::Unmapped
        );
    }

    // Polls the devices whenever the instance asks, or never if it's `None`.
    struct TestPoller(Option<Arc<wgpu_core::global::Global>>);

    impl crate::PollNotifier for TestPoller {
        fn notify(&self, _request: crate::PollDevicesRequest) {
            if let Some(instance) = &self.0 {
                instance.poll_all_devices(false).unwrap();
            }
        }
    }

    struct MapAsyncState {
        instance: Arc<wgpu_core::global::Global>,
        poller: TestPoller,
        table: wasmtime::component::ResourceTable,
        options: crate::WasiWebGpuOptions,
    }

    impl crate::WasiWebGpuCtxView for MapAsyncState {
        fn webgpu_ctx(&mut self) -> WasiWebGpuCtx<'_> {
            WasiWebGpuCtx {
                instance: &self.instance,
                poll_notifier: &self.poller,
                table: &mut self.table,
                options: &self.options,
            }
        }
    }

    fn map_async_store(
        instance: &Arc<wgpu_core::global::Global>,
        poll: bool,
    ) -> wasmtime::Store<MapAsyncState> {
        let mut config = wasmtime::Config::new();
        config.wasm_component_model_async(true);
        let engine = wasmtime::Engine::new(&config).unwrap();
        wasmtime::Store::new(
            &engine,
            MapAsyncState {
                instance: Arc::clone(instance),
                poller: TestPoller(poll.then(|| Arc::clone(instance))),
                table: wasmtime::component::ResourceTable::new(),
                options: Default::default(),
            },
        )
    }

    fn push_buffer(
        store: &mut wasmtime::Store<MapAsyncState>,
        device: wgpu_core::id::DeviceId,
        error_handler: &Arc<ErrorHandler>,
        usage: wgpu_types::BufferUsages,
        mapped_at_creation: bool,
    ) -> u32 {
        let instance = Arc::clone(&store.data().instance);
        let (buffer_id, err) = instance.device_create_buffer(
            device,
            &wgpu_types::BufferDescriptor {
                label: None,
                size: 16,
                usage,
                mapped_at_creation,
            },
            None,
        );
        assert!(err.is_none(), "{err:?}");
        let map_state = match mapped_at_creation {
            true => webgpu::GpuBufferMapState::Mapped,
            false => webgpu::GpuBufferMapState::Unmapped,
        };
        store
            .data_mut()
            .table
            .push(Buffer {
                buffer_id: Owned::new(&instance, buffer_id),
                size: 16,
                usage,
                map_state,
                error_handler: Arc::clone(error_handler),
            })
            .unwrap()
            .rep()
    }

    async fn map_async(
        accessor: &Accessor<MapAsyncState>,
        buffer: u32,
        mode: webgpu::GpuMapMode,
    ) -> Result<(), webgpu::MapAsyncError> {
        let accessor = accessor.with_getter::<crate::HasWasiWebGpuCtx>(
            <MapAsyncState as crate::WasiWebGpuCtxView>::webgpu_ctx,
        );
        <crate::HasWasiWebGpuCtx as webgpu::HostGpuBufferWithStore<MapAsyncState>>::map_async(
            &accessor,
            Resource::new_borrow(buffer),
            mode,
            None,
            None,
        )
        .await
        .unwrap()
    }

    fn map_state(
        store: &mut wasmtime::Store<MapAsyncState>,
        buffer: u32,
    ) -> webgpu::GpuBufferMapState {
        store
            .data()
            .table
            .get(&Resource::<Buffer>::new_borrow(buffer))
            .unwrap()
            .map_state
    }

    fn assert_map_async_error(
        result: Result<(), webgpu::MapAsyncError>,
        kind: webgpu::MapAsyncErrorKind,
    ) {
        match result {
            Err(e) if std::mem::discriminant(&e.kind) == std::mem::discriminant(&kind) => {}
            other => panic!("expected {kind:?}, got {other:?}"),
        }
    }

    #[test]
    fn map_async_rejects_instead_of_panicking() {
        let (instance, device, _queue) = noop_device();
        let mut store = map_async_store(&instance, true);
        let error_handler = Arc::new(ErrorHandler::default());
        let read = push_buffer(
            &mut store,
            device,
            &error_handler,
            wgpu_types::BufferUsages::MAP_READ,
            false,
        );
        let mapped = push_buffer(
            &mut store,
            device,
            &error_handler,
            wgpu_types::BufferUsages::MAP_WRITE,
            true,
        );

        let map = |store: &mut wasmtime::Store<MapAsyncState>, buffer, mode| {
            error_handler.push_scope(webgpu::GpuErrorFilter::Validation);
            let result = futures::executor::block_on(
                store.run_concurrent(async |accessor| map_async(accessor, buffer, mode).await),
            )
            .unwrap();
            (result, error_handler.pop_scope().unwrap())
        };

        // Not exactly one of READ or WRITE.
        let (result, error) = map(
            &mut store,
            read,
            webgpu::GpuMapMode::READ | webgpu::GpuMapMode::WRITE,
        );
        assert_map_async_error(result, webgpu::MapAsyncErrorKind::OperationError);
        // TODO: should also generate a validation error.
        assert!(error.is_none());
        // Missing the MAP_WRITE usage.
        let (result, error) = map(&mut store, read, webgpu::GpuMapMode::WRITE);
        assert_map_async_error(result, webgpu::MapAsyncErrorKind::OperationError);
        assert!(error.is_some());
        // Already mapped.
        let (result, error) = map(&mut store, mapped, webgpu::GpuMapMode::WRITE);
        assert_map_async_error(result, webgpu::MapAsyncErrorKind::OperationError);
        assert!(error.is_some());

        assert_eq!(
            map_state(&mut store, read),
            webgpu::GpuBufferMapState::Unmapped
        );
        assert_eq!(
            map_state(&mut store, mapped),
            webgpu::GpuBufferMapState::Mapped
        );

        let (result, error) = map(&mut store, read, webgpu::GpuMapMode::READ);
        assert!(result.is_ok(), "{result:?}");
        assert!(error.is_none());
        assert_eq!(
            map_state(&mut store, read),
            webgpu::GpuBufferMapState::Mapped
        );
    }

    #[test]
    fn map_async_aborts_on_unmap_destroy_and_device_loss() {
        let (instance, device, _queue) = noop_device();
        // Never polls, so the map stays pending until it's unmapped.
        let mut store = map_async_store(&instance, false);
        let error_handler = Arc::new(ErrorHandler::default());
        let buffer = push_buffer(
            &mut store,
            device,
            &error_handler,
            wgpu_types::BufferUsages::MAP_READ,
            false,
        );

        error_handler.push_scope(webgpu::GpuErrorFilter::Validation);
        let result = futures::executor::block_on(store.run_concurrent(async |accessor| {
            let (result, ()) = futures::join!(
                map_async(accessor, buffer, webgpu::GpuMapMode::READ),
                async {
                    accessor.with(|mut access| {
                        webgpu::HostGpuBuffer::unmap(
                            &mut access.get().webgpu_ctx(),
                            Resource::new_borrow(buffer),
                        )
                        .unwrap()
                        .unwrap()
                    })
                },
            );
            result
        }))
        .unwrap();
        assert_map_async_error(result, webgpu::MapAsyncErrorKind::AbortError);
        assert!(error_handler.pop_scope().unwrap().is_none());
        assert_eq!(
            map_state(&mut store, buffer),
            webgpu::GpuBufferMapState::Unmapped
        );

        // Destroying the buffer also aborts a pending map.
        let destroyed = push_buffer(
            &mut store,
            device,
            &error_handler,
            wgpu_types::BufferUsages::MAP_READ,
            false,
        );
        let result = futures::executor::block_on(store.run_concurrent(async |accessor| {
            let (result, ()) = futures::join!(
                map_async(accessor, destroyed, webgpu::GpuMapMode::READ),
                async {
                    accessor.with(|mut access| {
                        webgpu::HostGpuBuffer::destroy(
                            &mut access.get().webgpu_ctx(),
                            Resource::new_borrow(destroyed),
                        )
                        .unwrap()
                    })
                },
            );
            result
        }))
        .unwrap();
        assert_map_async_error(result, webgpu::MapAsyncErrorKind::AbortError);
        assert_eq!(
            map_state(&mut store, destroyed),
            webgpu::GpuBufferMapState::Unmapped
        );

        instance.device_destroy(device);
        let result = futures::executor::block_on(store.run_concurrent(async |accessor| {
            map_async(accessor, buffer, webgpu::GpuMapMode::READ).await
        }))
        .unwrap();
        assert_map_async_error(result, webgpu::MapAsyncErrorKind::AbortError);
        assert_eq!(
            map_state(&mut store, buffer),
            webgpu::GpuBufferMapState::Unmapped
        );
    }

    fn assert_mapped_range_error<T: std::fmt::Debug>(
        result: Result<T, webgpu::GetMappedRangeError>,
        kind: webgpu::GetMappedRangeErrorKind,
    ) {
        match result {
            Err(e) if std::mem::discriminant(&e.kind) == std::mem::discriminant(&kind) => {}
            other => panic!("expected {kind:?}, got {other:?}"),
        }
    }

    #[test]
    fn mapped_range_set_fills_the_start_of_the_range() {
        let (instance, device, _queue) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table.push(mapped_buffer(&instance, device, 16)).unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let borrow = || Resource::<Buffer>::new_borrow(buffer.rep());

        webgpu::HostGpuBuffer::get_mapped_range_set_with_copy(
            &mut ctx,
            borrow(),
            vec![1, 2, 3, 4],
            Some(8),
            None,
        )
        .unwrap()
        .unwrap();
        let range = webgpu::HostGpuBuffer::get_mapped_range_get_with_copy(
            &mut ctx,
            borrow(),
            Some(8),
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(range[..4], [1, 2, 3, 4]);
        assert_eq!(range.len(), 8);

        assert_mapped_range_error(
            webgpu::HostGpuBuffer::get_mapped_range_set_with_copy(
                &mut ctx,
                borrow(),
                vec![0; 12],
                Some(8),
                None,
            )
            .unwrap(),
            webgpu::GetMappedRangeErrorKind::RangeError,
        );
    }

    #[test]
    fn invalid_mapped_range_is_an_operation_error() {
        let (instance, device, _queue) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table.push(mapped_buffer(&instance, device, 16)).unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let borrow = || Resource::<Buffer>::new_borrow(buffer.rep());

        // Past the end, an offset that isn't a multiple of 8, and a size that
        // isn't a multiple of 4.
        for (offset, size) in [(Some(32), None), (Some(4), None), (None, Some(6))] {
            assert_mapped_range_error(
                webgpu::HostGpuBuffer::get_mapped_range_get_with_copy(
                    &mut ctx,
                    borrow(),
                    offset,
                    size,
                )
                .unwrap(),
                webgpu::GetMappedRangeErrorKind::OperationError,
            );
            assert_mapped_range_error(
                webgpu::HostGpuBuffer::get_mapped_range_set_with_copy(
                    &mut ctx,
                    borrow(),
                    vec![],
                    offset,
                    size,
                )
                .unwrap(),
                webgpu::GetMappedRangeErrorKind::OperationError,
            );
        }
    }

    /// Runs `f` inside a validation error scope and returns the error the
    /// scope caught.
    fn validation_error(
        error_handler: &ErrorHandler,
        f: impl FnOnce() -> wasmtime::Result<()>,
    ) -> Option<webgpu::GpuError> {
        error_handler.push_scope(webgpu::GpuErrorFilter::Validation);
        f().unwrap();
        error_handler.pop_scope().unwrap()
    }

    #[test]
    fn submitting_a_command_buffer_twice_is_a_validation_error() {
        let (instance, device, queue) = noop_device();
        let (encoder, err) = instance.device_create_command_encoder(
            device,
            &wgpu_types::CommandEncoderDescriptor::default(),
            None,
        );
        assert!(err.is_none(), "{err:?}");
        let (command_buffer, err) = instance.command_encoder_finish(
            encoder,
            &wgpu_types::CommandBufferDescriptor::default(),
            None,
        );
        assert!(err.is_none(), "{err:?}");
        let mut table = wasmtime::component::ResourceTable::new();
        let command_buffer = table.push(Owned::new(&instance, command_buffer)).unwrap();
        let error_handler = Arc::new(ErrorHandler::default());
        let queue = table
            .push(Queue {
                queue: Arc::new(Owned::new(&instance, queue)),
                error_handler: Arc::clone(&error_handler),
            })
            .unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let submit = |ctx: &mut WasiWebGpuCtx| {
            webgpu::HostGpuQueue::submit(
                ctx,
                Resource::new_borrow(queue.rep()),
                vec![Resource::new_borrow(command_buffer.rep())],
            )
        };

        assert!(validation_error(&error_handler, || submit(&mut ctx)).is_none());
        let err = validation_error(&error_handler, || submit(&mut ctx));
        assert!(err.is_some(), "the second submit wasn't rejected");
    }

    #[test]
    fn write_buffer_to_an_unaligned_offset_is_a_validation_error() {
        let (instance, device, queue) = noop_device();
        let (buffer_id, err) = instance.device_create_buffer(
            device,
            &wgpu_types::BufferDescriptor {
                label: None,
                size: 16,
                usage: wgpu_types::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
            None,
        );
        assert!(err.is_none(), "{err:?}");
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table
            .push(Buffer {
                buffer_id: Owned::new(&instance, buffer_id),
                size: 16,
                usage: wgpu_types::BufferUsages::COPY_DST,
                map_state: webgpu::GpuBufferMapState::Unmapped,
                error_handler: Arc::new(ErrorHandler::default()),
            })
            .unwrap();
        let error_handler = Arc::new(ErrorHandler::default());
        let queue_entry = table
            .push(Queue {
                queue: Arc::new(Owned::new(&instance, queue)),
                error_handler: Arc::clone(&error_handler),
            })
            .unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let mut write = |buffer_offset| {
            webgpu::HostGpuQueue::write_buffer_with_copy(
                &mut ctx,
                Resource::new_borrow(queue_entry.rep()),
                Resource::new_borrow(buffer.rep()),
                buffer_offset,
                vec![0; 4],
                None,
                None,
            )
            .map(|result| result.unwrap())
        };

        assert!(validation_error(&error_handler, || write(4)).is_none());
        assert!(validation_error(&error_handler, || write(2)).is_some());
        assert!(validation_error(&error_handler, || write(16)).is_some());
    }

    #[test]
    fn write_buffer_data_range_is_checked() {
        let (instance, device, queue) = noop_device();
        let (buffer_id, err) = instance.device_create_buffer(
            device,
            &wgpu_types::BufferDescriptor {
                label: None,
                size: 16,
                usage: wgpu_types::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
            None,
        );
        assert!(err.is_none(), "{err:?}");
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table
            .push(Buffer {
                buffer_id: Owned::new(&instance, buffer_id),
                size: 16,
                usage: wgpu_types::BufferUsages::COPY_DST,
                map_state: webgpu::GpuBufferMapState::Unmapped,
                error_handler: Arc::new(ErrorHandler::default()),
            })
            .unwrap();
        let queue = table
            .push(Queue {
                queue: Arc::new(Owned::new(&instance, queue)),
                error_handler: Arc::new(ErrorHandler::default()),
            })
            .unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let mut write = |data: Vec<u8>, data_offset, size| {
            webgpu::HostGpuQueue::write_buffer_with_copy(
                &mut ctx,
                Resource::new_borrow(queue.rep()),
                Resource::new_borrow(buffer.rep()),
                0,
                data,
                data_offset,
                size,
            )
            .unwrap()
        };

        for (data_offset, size) in [
            (None, None),
            (Some(4), None),
            (Some(4), Some(8)),
            (Some(16), None),
        ] {
            let result = write(vec![0; 16], data_offset, size);
            assert!(result.is_ok(), "{data_offset:?}/{size:?}: {result:?}");
        }

        for (len, data_offset, size) in [
            // Out of range.
            (16, Some(17), None),
            (16, None, Some(20)),
            (16, Some(8), Some(12)),
            // Values that would overflow `data_offset + size`, or truncate as `usize` on 32-bit hosts.
            (16, Some(u64::MAX), None),
            (16, Some(4), Some(u64::MAX)),
            (16, Some(1 << 32), None),
            // Not a multiple of 4 bytes.
            (16, None, Some(3)),
            (16, Some(1), None),
            (15, None, None),
        ] {
            let result = write(vec![0; len], data_offset, size);
            assert!(
                matches!(
                    result,
                    Err(webgpu::WriteBufferError {
                        kind: webgpu::WriteBufferErrorKind::OperationError,
                        ..
                    })
                ),
                "{len}/{data_offset:?}/{size:?}: {result:?}"
            );
        }
    }

    #[test]
    fn bind_group_from_a_texture_releases_its_implicit_view() {
        let (instance, device, queue) = noop_device();
        let adapter = instance
            .request_adapter(
                &wgpu_types::RequestAdapterOptions::default(),
                wgpu_types::Backends::NOOP,
                None,
            )
            .unwrap();
        let texture_descriptor = wgpu_types::TextureDescriptor {
            label: None,
            size: wgpu_types::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu_types::TextureDimension::D2,
            format: wgpu_types::TextureFormat::Rgba8Unorm,
            usage: wgpu_types::TextureUsages::TEXTURE_BINDING,
            view_formats: vec![],
        };
        let (texture_id, err) = instance.device_create_texture(device, &texture_descriptor, None);
        assert!(err.is_none(), "{err:?}");
        let (layout_id, err) = instance.device_create_bind_group_layout(
            device,
            &wgpu_core::binding_model::BindGroupLayoutDescriptor {
                label: None,
                entries: std::borrow::Cow::Owned(vec![wgpu_types::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu_types::ShaderStages::FRAGMENT,
                    ty: wgpu_types::BindingType::Texture {
                        sample_type: wgpu_types::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu_types::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }]),
            },
            None,
        );
        assert!(err.is_none(), "{err:?}");
        let error_handler = Arc::new(ErrorHandler::default());
        let mut table = wasmtime::component::ResourceTable::new();
        let device = table
            .push(Device {
                device: Arc::new(Owned::new(&instance, device)),
                queue: Arc::new(Owned::new(&instance, queue)),
                adapter: Arc::new(Owned::new(&instance, adapter)),
                error_handler: Arc::clone(&error_handler),
                lost: DeviceLost::new().1,
            })
            .unwrap();
        let texture = table
            .push(Texture::new(
                Owned::new(&instance, texture_id),
                &texture_descriptor,
                Arc::clone(&error_handler),
            ))
            .unwrap();
        let layout = table.push(Owned::new(&instance, layout_id)).unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };

        let mut bind_group = None;
        let err = validation_error(&error_handler, || {
            bind_group = Some(webgpu::HostGpuDevice::create_bind_group(
                &mut ctx,
                Resource::new_borrow(device.rep()),
                webgpu::GpuBindGroupDescriptor {
                    layout: Resource::new_borrow(layout.rep()),
                    entries: vec![webgpu::GpuBindGroupEntry {
                        binding: 0,
                        resource: webgpu::GpuBindingResource::GpuTexture(Resource::new_borrow(
                            texture.rep(),
                        )),
                    }],
                    label: None,
                },
            )?);
            Ok(())
        });
        assert!(err.is_none(), "{err:?}");
        let bind_group = bind_group.unwrap();

        // The bind group keeps the view alive, but the hub no longer holds it.
        assert!(ctx.table.get(&bind_group).is_ok());
        let hub = instance.generate_report().hub;
        assert_eq!(
            hub.texture_views.num_allocated, 0,
            "texture view left in the hub"
        );
        assert_eq!(hub.bind_groups.num_allocated, 1);
    }

    #[test]
    fn compilation_message_positions_are_utf8_bytes() {
        let (instance, device, _queue) = noop_device();
        let source = "// header\n/* \u{e9}\u{1F600} */ fn f() -> u32 { return 1u + 1i; }";
        let (_shader, err) = instance.device_create_shader_module(
            device,
            &wgpu_core::pipeline::ShaderModuleDescriptor {
                label: None,
                runtime_checks: wgpu_types::ShaderRuntimeChecks::default(),
            },
            wgpu_core::pipeline::ShaderModuleSource::Wgsl(Cow::Borrowed(source)),
            None,
        );
        let message = CompilationMessage::from_error(&err.expect("shader should fail to compile"));
        let start = message.offset as usize;
        let end = start + message.length as usize;
        assert_eq!(
            &source[start..end],
            "fn f() -> u32 { return 1u + 1i; }",
            "{message:?}"
        );
        assert_eq!(message.line_num, 2);
        assert_eq!(message.line_pos as usize, start - "// header\n".len() + 1);
    }
}
