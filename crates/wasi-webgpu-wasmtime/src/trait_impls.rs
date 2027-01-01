use futures::channel::oneshot;
use shared::{FuturePipeMap, StreamPipeMap};
use std::{borrow::Cow, collections::HashMap, fmt, mem, sync::Arc};
use wasmtime::{
    bail,
    component::{Access, Accessor, FutureReader, Resource, ResourceTable, StreamReader},
};
use wgpu_types::error::{ErrorType, WebGpuError};

use crate::{
    to_core_conversions::ToCore,
    types::{
        BindGroup, BindGroupLayout, Buffer, CommandBuffer, CommandEncoder, CompilationInfo,
        ComputePassEncoder, ComputePipeline, Device, MapState, MappedRange, PipelineLayout,
        QuerySet, Queue, RenderBundle, RenderBundleEncoder, RenderPassEncoder, RenderPipeline,
        Sampler, ShaderModule, Texture, TextureView, WgslLanguageFeatures,
    },
    wasi::webgpu::webgpu,
    WasiWebGpuCtx, WasiWebGpuCtxView, PREFERRED_CANVAS_FORMAT,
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
        let info = self.table.get(&device)?.device.adapter_info();
        let info = self.table.push(info)?;
        Ok(info)
    }

    fn create_command_encoder(
        &mut self,
        device: Resource<Device>,
        descriptor: Option<webgpu::GpuCommandEncoderDescriptor>,
    ) -> wasmtime::Result<Resource<CommandEncoder>> {
        let label = descriptor
            .as_ref()
            .and_then(|d| d.label.as_deref())
            .unwrap_or("")
            .to_owned();
        let device = self.table.get(&device)?;

        let command_encoder = device.device.create_command_encoder(
            &descriptor
                .map(|d| d.to_core(self.table))
                .unwrap_or(wgpu_types::CommandEncoderDescriptor::default()),
        );

        Ok(self.table.push(CommandEncoder {
            label,
            command_encoder,
        })?)
    }

    fn create_shader_module(
        &mut self,
        device: Resource<Device>,
        descriptor: webgpu::GpuShaderModuleDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuShaderModule>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let device = self.table.get(&device)?;

        let code =
            wgpu_core::pipeline::ShaderModuleSource::Wgsl(Cow::Owned(descriptor.code.to_owned()));
        let shader_module = device
            .device
            .create_shader_module(&descriptor.to_core(self.table), code);

        Ok(self.table.push(ShaderModule {
            label,
            shader_module,
        })?)
    }

    fn create_render_pipeline(
        &mut self,
        device: Resource<Device>,
        descriptor: webgpu::GpuRenderPipelineDescriptor,
    ) -> wasmtime::Result<Resource<RenderPipeline>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let device = self.table.get(&device)?;

        let render_pipeline = device
            .device
            .create_render_pipeline(descriptor.to_core(self.table).into());

        Ok(self.table.push(RenderPipeline {
            label,
            render_pipeline,
        })?)
    }

    fn queue(&mut self, device: Resource<Device>) -> wasmtime::Result<Resource<webgpu::GpuQueue>> {
        let device = self.table.get(&device)?;
        Ok(self.table.push(Queue {
            queue: Arc::clone(&device.queue),
            label: Arc::clone(&device.queue_label),
        })?)
    }

    fn features(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
    ) -> wasmtime::Result<Resource<webgpu::GpuSupportedFeatures>> {
        let features = *self.table.get(&device)?.device.features();
        Ok(self.table.push(features)?)
    }

    fn limits(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
    ) -> wasmtime::Result<Resource<webgpu::GpuSupportedLimits>> {
        let limits = self.table.get(&device)?.device.limits().clone();
        Ok(self.table.push(limits)?)
    }

    fn destroy(&mut self, device: Resource<webgpu::GpuDevice>) -> wasmtime::Result<()> {
        self.table.get(&device)?.device.destroy();
        // `Device::destroy` only marks the device invalid. wgpu reports it lost later, once a poll finds its queue empty, and nothing else would poll an idle device.
        // https://docs.rs/wgpu-core/31.0.1/src/wgpu_core/device/resource.rs.html#5758-5778
        self.request_poll();
        Ok(())
    }

    fn create_buffer(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuBufferDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuBuffer>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let device = self.table.get(&device)?;
        let descriptor = descriptor.to_core(self.table);

        let buffer = device.device.create_buffer(&descriptor);

        Ok(self
            .table
            .push(Buffer::new(buffer, label, descriptor.mapped_at_creation)?)?)
    }

    fn create_texture(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuTextureDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuTexture>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let device = self.table.get(&device)?;

        let descriptor = descriptor.to_core(self.table);
        let texture = device.device.create_texture(&descriptor);

        Ok(self.table.push(Texture { label, texture })?)
    }

    fn create_sampler(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: Option<webgpu::GpuSamplerDescriptor>,
    ) -> wasmtime::Result<Resource<webgpu::GpuSampler>> {
        let label = descriptor
            .as_ref()
            .and_then(|d| d.label.as_deref())
            .unwrap_or("")
            .to_owned();
        let device = self.table.get(&device)?;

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
                // anisotropy_clamp corresponds to maxAnisotropy
                // https://github.com/gfx-rs/wgpu/blob/2cbe919ce41d8ce7d82481485e553ed2ac84ec07/wgpu/src/backend/webgpu.rs#L2736
                anisotropy_clamp: 1,
                // border_color is not present in WebGPU
                border_color: None,
            });

        let sampler = device.device.create_sampler(&descriptor);

        Ok(self.table.push(Sampler { label, sampler })?)
    }

    fn create_bind_group_layout(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuBindGroupLayoutDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuBindGroupLayout>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let device = self.table.get(&device)?;

        let bind_group_layout = device
            .device
            .create_bind_group_layout(&descriptor.to_core(self.table));

        Ok(self.table.push(BindGroupLayout {
            label,
            bind_group_layout,
        })?)
    }

    fn create_pipeline_layout(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuPipelineLayoutDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuPipelineLayout>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let device = self.table.get(&device)?;

        let pipeline_layout = device
            .device
            .create_pipeline_layout(&descriptor.to_core(self.table));

        Ok(self.table.push(PipelineLayout {
            label,
            pipeline_layout,
        })?)
    }

    fn create_bind_group(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuBindGroupDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuBindGroup>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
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
                            // The bind group keeps its own reference to the view, so it's released along with the bind group.
                            // https://docs.rs/wgpu-core/31.0.1/src/wgpu_core/device/resource.rs.html#3609
                            let view =
                                webgpu::HostGpuTexture::create_view(self, texture, None).unwrap();
                            let view = self.table.delete(view).unwrap();
                            wgpu_core::binding_model::BindingResource::TextureView(
                                view.texture_view,
                            )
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

        let bind_group = self
            .table
            .get(&device)?
            .device
            .create_bind_group(&descriptor);

        Ok(self.table.push(BindGroup { label, bind_group })?)
    }

    fn create_compute_pipeline(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuComputePipelineDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuComputePipeline>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let device = self.table.get(&device)?;

        let compute_pipeline = device
            .device
            .create_compute_pipeline(descriptor.to_core(self.table));

        Ok(self.table.push(ComputePipeline {
            label,
            compute_pipeline,
        })?)
    }

    fn create_render_bundle_encoder(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuRenderBundleEncoderDescriptor,
    ) -> wasmtime::Result<Resource<webgpu::GpuRenderBundleEncoder>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let device = self.table.get(&device)?;
        let render_bundle_encoder = device
            .device
            .create_render_bundle_encoder(&descriptor.to_core(self.table));
        Ok(self.table.push(RenderBundleEncoder {
            label,
            render_bundle_encoder: *render_bundle_encoder,
        })?)
    }

    fn create_query_set(
        &mut self,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuQuerySetDescriptor,
    ) -> wasmtime::Result<Result<Resource<webgpu::GpuQuerySet>, webgpu::CreateQuerySetError>> {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let device = self.table.get(&device)?;

        let type_ = descriptor.type_;
        let count = descriptor.count;
        let query_set = device
            .device
            .create_query_set(&descriptor.to_core(self.table));

        Ok(Ok(self.table.push(QuerySet {
            label,
            query_set,
            type_,
            count,
        })?))
    }

    fn label(&mut self, resource: Resource<webgpu::GpuDevice>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuDevice>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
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
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        accessor.with(|mut access| {
            let ctx = access.get();
            let device = ctx.table.get(&device)?;
            let descriptor = descriptor.to_core(ctx.table);
            Ok(
                match device.device.create_compute_pipeline_or_error(descriptor) {
                    Ok(compute_pipeline) => Ok(ctx.table.push(ComputePipeline {
                        label,
                        compute_pipeline,
                    })?),
                    Err(error) => Err(create_pipeline_error(error)),
                },
            )
        })
    }

    async fn create_render_pipeline_async(
        accessor: &Accessor<T, Self>,
        device: Resource<webgpu::GpuDevice>,
        descriptor: webgpu::GpuRenderPipelineDescriptor,
    ) -> wasmtime::Result<Result<Resource<webgpu::GpuRenderPipeline>, webgpu::CreatePipelineError>>
    {
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        accessor.with(|mut access| {
            let ctx = access.get();
            let device = ctx.table.get(&device)?;
            let descriptor: wgpu_core::pipeline::ResolvedGeneralRenderPipelineDescriptor =
                descriptor.to_core(ctx.table).into();
            Ok(
                match device.device.create_render_pipeline_or_error(descriptor) {
                    Ok(render_pipeline) => Ok(ctx.table.push(RenderPipeline {
                        label,
                        render_pipeline,
                    })?),
                    Err(error) => Err(create_pipeline_error(error)),
                },
            )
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
        let label = descriptor
            .as_ref()
            .and_then(|d| d.label.as_deref())
            .unwrap_or("")
            .to_owned();
        let texture = &self.table.get(&texture)?.texture;
        let texture_view = texture.create_view(
            &descriptor
                .map(|d| d.to_core(self.table))
                .transpose()?
                .unwrap_or(wgpu_core::resource::TextureViewDescriptor::default()),
        );
        Ok(self.table.push(TextureView {
            label,
            texture_view,
        })?)
    }

    fn destroy(&mut self, texture: Resource<webgpu::GpuTexture>) -> wasmtime::Result<()> {
        self.table.get(&texture)?.texture.destroy();
        Ok(())
    }

    fn width(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuIntegerCoordinateOut> {
        let texture = &self.table.get(&texture)?.texture;
        Ok(texture.descriptor().size.width)
    }

    fn height(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuIntegerCoordinateOut> {
        let texture = &self.table.get(&texture)?.texture;
        Ok(texture.descriptor().size.height)
    }

    fn depth_or_array_layers(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuIntegerCoordinateOut> {
        let texture = &self.table.get(&texture)?.texture;
        Ok(texture.descriptor().size.depth_or_array_layers)
    }

    fn mip_level_count(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuIntegerCoordinateOut> {
        let texture = &self.table.get(&texture)?.texture;
        Ok(texture.descriptor().mip_level_count)
    }

    fn sample_count(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuSize32Out> {
        let texture = &self.table.get(&texture)?.texture;
        Ok(texture.descriptor().sample_count)
    }

    fn dimension(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuTextureDimension> {
        let texture = &self.table.get(&texture)?.texture;
        Ok(texture.descriptor().dimension.into())
    }

    fn format(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuTextureFormat> {
        let texture = &self.table.get(&texture)?.texture;
        texture.descriptor().format.try_into()
    }

    fn usage(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<webgpu::GpuTextureUsage> {
        let texture = &self.table.get(&texture)?.texture;
        texture.descriptor().usage.try_into()
    }

    fn texture_binding_view_dimension(
        &mut self,
        texture: Resource<webgpu::GpuTexture>,
    ) -> wasmtime::Result<Option<webgpu::GpuTextureViewDimension>> {
        Ok(self
            .table
            .get(&texture)?
            .texture
            .texture_binding_view_dimension()
            .map(|d| d.into()))
    }

    fn label(&mut self, resource: Resource<webgpu::GpuTexture>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuTexture>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn drop(&mut self, texture: Resource<webgpu::GpuTexture>) -> wasmtime::Result<()> {
        self.table.delete(texture)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuTextureView for WasiWebGpuCtx<'a> {
    fn label(&mut self, resource: Resource<webgpu::GpuTextureView>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuTextureView>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn drop(&mut self, view: Resource<webgpu::GpuTextureView>) -> wasmtime::Result<()> {
        self.table.delete(view)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuCommandBuffer for WasiWebGpuCtx<'a> {
    fn label(&mut self, resource: Resource<webgpu::GpuCommandBuffer>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuCommandBuffer>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn drop(&mut self, command_buffer: Resource<webgpu::GpuCommandBuffer>) -> wasmtime::Result<()> {
        self.table.delete(command_buffer)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuShaderModule for WasiWebGpuCtx<'a> {
    fn label(&mut self, resource: Resource<webgpu::GpuShaderModule>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuShaderModule>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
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
            let messages = table
                .get(&shader)?
                .shader_module
                .compilation_info()
                .messages
                .iter()
                .map(Into::into)
                .collect();
            Ok(table.push(CompilationInfo { messages })?)
        })
    }
}

impl<'a> webgpu::HostGpuRenderPipeline for WasiWebGpuCtx<'a> {
    fn label(&mut self, resource: Resource<RenderPipeline>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<RenderPipeline>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn get_bind_group_layout(
        &mut self,
        pipeline: Resource<RenderPipeline>,
        index: u32,
    ) -> wasmtime::Result<Resource<webgpu::GpuBindGroupLayout>> {
        let layout = self
            .table
            .get(&pipeline)?
            .render_pipeline
            .get_bind_group_layout(index);
        // https://www.w3.org/TR/webgpu/#dom-gpuobjectbase-label
        // From the spec:
        // > Two GPUObjectBase "wrapper" objects have completely separate label states, even if they refer to the same underlying object (for example returned by getBindGroupLayout()). The label property will not change except by being set from JavaScript.
        Ok(self.table.push(BindGroupLayout {
            label: String::new(),
            bind_group_layout: layout,
        })?)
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
        let features = self.table.get(&adapter)?.features();
        Ok(self.table.push(features)?)
    }

    fn limits(
        &mut self,
        adapter: Resource<webgpu::GpuAdapter>,
    ) -> wasmtime::Result<Resource<webgpu::GpuSupportedLimits>> {
        let limits = self.table.get(&adapter)?.limits();
        Ok(self.table.push(limits)?)
    }

    fn info(
        &mut self,
        adapter: Resource<webgpu::GpuAdapter>,
    ) -> wasmtime::Result<Resource<webgpu::GpuAdapterInfo>> {
        let info = self.table.get(&adapter)?.get_info();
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

            let label = descriptor
                .as_ref()
                .and_then(|d| d.label.as_deref())
                .unwrap_or("")
                .to_owned();
            let queue_label = descriptor
                .as_ref()
                .and_then(|d| d.default_queue.as_ref())
                .and_then(|q| q.label.as_deref())
                .unwrap_or("")
                .to_owned();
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
                    default_queue: wgpu_types::QueueDescriptor {
                        label: desc.default_queue.and_then(|q| q.label).map(|l| l.into()),
                    },
                    // trace is not present in WebGPU
                    trace: wgpu_types::Trace::default(),
                    // Don't enable any experimental features
                    experimental_features: wgpu_types::ExperimentalFeatures::disabled(),
                    // memory_hints is not present in WebGPU, comes from options
                    memory_hints: ctx.options.device_memory_hints.clone(),
                },
                None => wgpu_types::DeviceDescriptor::default(),
            };

            let device_queue_result = adapter.request_device(&descriptor);

            Ok(match device_queue_result {
                Ok((device, queue)) => {
                    let device = table.push(Device::new(device, queue, label, queue_label))?;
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
                        wgpu_core::instance::RequestDeviceError::AdapterConsumed
                        | wgpu_core::instance::RequestDeviceError::LimitsExceeded(_) => {
                            // From the spec:
                            // > 2. All of the requirements in the following steps must be met.
                            // >  1. adapter.[[state]] must not be "consumed".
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
                        wgpu_core::instance::RequestDeviceError::ExperimentalFeaturesNotEnabled(
                            _,
                        ) => {
                            // Unavailable features, as in step 1 above.
                            Err(webgpu::RequestDeviceError {
                                kind: webgpu::RequestDeviceErrorKind::TypeError,
                                message,
                            })
                        }
                        // The spec wants an already-lost device here, which we can't build.
                        _ => Err(webgpu::RequestDeviceError {
                            kind: webgpu::RequestDeviceErrorKind::OperationError,
                            message,
                        }),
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
            .map(|buffer| Ok(Arc::clone(&self.table.get(&buffer)?.command_buffer)))
            .collect::<wasmtime::Result<Vec<_>>>()?;
        self.table.get(&queue)?.queue.submit(&command_buffers);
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
        let buffer = &self.table.get(&buffer)?.buffer;
        let queue = &self.table.get(&queue)?.queue;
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
        let data = cap_write_buffer(data, buffer_offset, buffer.size());
        queue.write_buffer(Arc::clone(buffer), buffer_offset, data);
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
        self.table
            .get(&queue)?
            .queue
            .write_texture(destination, &data, &data_layout, &size);
        Ok(())
    }

    fn label(&mut self, resource: Resource<webgpu::GpuQueue>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.lock().unwrap().clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuQueue>,
        label: String,
    ) -> wasmtime::Result<()> {
        *self.table.get(&resource)?.label.lock().unwrap() = label;
        Ok(())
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
            let (sender, receiver) = oneshot::channel();
            ctx.table
                .get(&queue)?
                .queue
                .on_submitted_work_done(Box::new(move || {
                    let _ = sender.send(());
                }));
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
        let label = descriptor.label.as_deref().unwrap_or("").to_owned();
        let command_encoder = &self.table.get(&command_encoder)?.command_encoder;
        let timestamp_writes = descriptor.timestamp_writes.map(|tw| tw.to_core(self.table));
        // can't use to_core because depth_stencil_attachment is Option<&x>.
        let depth_stencil_attachment = descriptor
            .depth_stencil_attachment
            .map(|d| d.to_core(self.table));
        let descriptor = wgpu_core::command::ResolvedRenderPassDescriptor {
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
                .map(|oqs| Arc::clone(&self.table.get(&oqs).unwrap().query_set)),
            // multiview_mask is not present in WebGPU
            multiview_mask: None,
            // TODO: self.max_draw_count not used
        };
        let render_pass = command_encoder.begin_render_pass(descriptor);

        Ok(self.table.push(RenderPassEncoder { label, render_pass })?)
    }

    fn finish(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        descriptor: Option<webgpu::GpuCommandBufferDescriptor>,
    ) -> wasmtime::Result<Resource<webgpu::GpuCommandBuffer>> {
        let label = descriptor
            .as_ref()
            .and_then(|d| d.label.as_deref())
            .unwrap_or("")
            .to_owned();
        let command_encoder = &self.table.get(&command_encoder)?.command_encoder;
        let command_buffer = command_encoder.finish(
            &descriptor
                .map(|d| d.to_core(self.table))
                .unwrap_or(wgpu_types::CommandBufferDescriptor::default()),
        );
        Ok(self.table.push(CommandBuffer {
            label,
            command_buffer,
        })?)
    }

    fn begin_compute_pass(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        descriptor: Option<webgpu::GpuComputePassDescriptor>,
    ) -> wasmtime::Result<Resource<webgpu::GpuComputePassEncoder>> {
        let label = descriptor
            .as_ref()
            .and_then(|d| d.label.as_deref())
            .unwrap_or("")
            .to_owned();
        let command_encoder = &self.table.get(&command_encoder)?.command_encoder;
        let compute_pass = command_encoder.begin_compute_pass(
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
        Ok(self.table.push(ComputePassEncoder {
            label,
            compute_pass,
        })?)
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
        let source = &self.table.get(&source)?.buffer;
        let destination = &self.table.get(&destination)?.buffer;
        // https://www.w3.org/TR/webgpu/#dom-gpucommandencoder-copybuffertobuffer
        // Note: wasi:webgpu uses `option` for offsets in lieu of the shorthand overload
        self.table
            .get(&command_encoder)?
            .command_encoder
            .copy_buffer_to_buffer(
                Arc::clone(source),
                source_offset.unwrap_or(0),
                Arc::clone(destination),
                destination_offset.unwrap_or(0),
                size,
            );
        Ok(())
    }

    fn copy_buffer_to_texture(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        source: webgpu::GpuTexelCopyBufferInfo,
        destination: webgpu::GpuTexelCopyTextureInfo,
        copy_size: webgpu::GpuExtent3D,
    ) -> wasmtime::Result<()> {
        self.table
            .get(&command_encoder)?
            .command_encoder
            .copy_buffer_to_texture(
                &source.to_core(self.table),
                &destination.to_core(self.table),
                &copy_size.to_core(self.table),
            );
        Ok(())
    }

    fn copy_texture_to_buffer(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        source: webgpu::GpuTexelCopyTextureInfo,
        destination: webgpu::GpuTexelCopyBufferInfo,
        copy_size: webgpu::GpuExtent3D,
    ) -> wasmtime::Result<()> {
        self.table
            .get(&command_encoder)?
            .command_encoder
            .copy_texture_to_buffer(
                &source.to_core(self.table),
                &destination.to_core(self.table),
                &copy_size.to_core(self.table),
            );
        Ok(())
    }

    fn copy_texture_to_texture(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        source: webgpu::GpuTexelCopyTextureInfo,
        destination: webgpu::GpuTexelCopyTextureInfo,
        copy_size: webgpu::GpuExtent3D,
    ) -> wasmtime::Result<()> {
        self.table
            .get(&command_encoder)?
            .command_encoder
            .copy_texture_to_texture(
                &source.to_core(self.table),
                &destination.to_core(self.table),
                &copy_size.to_core(self.table),
            );
        Ok(())
    }

    fn clear_buffer(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        buffer: Resource<webgpu::GpuBuffer>,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let buffer = &self.table.get(&buffer)?.buffer;
        // https://www.w3.org/TR/webgpu/#gpucommandencoder
        self.table
            .get(&command_encoder)?
            .command_encoder
            .clear_buffer(Arc::clone(buffer), offset.unwrap_or(0), size);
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
        let query_set = &self.table.get(&query_set)?.query_set;
        let destination = &self.table.get(&destination)?.buffer;
        self.table
            .get(&command_encoder)?
            .command_encoder
            .resolve_query_set(
                Arc::clone(query_set),
                first_query,
                query_count,
                Arc::clone(destination),
                destination_offset,
            );
        Ok(())
    }

    fn label(&mut self, resource: Resource<CommandEncoder>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<CommandEncoder>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn push_debug_group(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        group_label: String,
    ) -> wasmtime::Result<()> {
        self.table
            .get(&command_encoder)?
            .command_encoder
            .push_debug_group(cap_debug_label(&group_label));
        Ok(())
    }

    fn pop_debug_group(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
    ) -> wasmtime::Result<()> {
        self.table
            .get(&command_encoder)?
            .command_encoder
            .pop_debug_group();
        Ok(())
    }

    fn insert_debug_marker(
        &mut self,
        command_encoder: Resource<CommandEncoder>,
        marker_label: String,
    ) -> wasmtime::Result<()> {
        self.table
            .get(&command_encoder)?
            .command_encoder
            .insert_debug_marker(cap_debug_label(&marker_label));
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
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        pipeline: Resource<webgpu::GpuRenderPipeline>,
    ) -> wasmtime::Result<()> {
        let pipeline = Arc::clone(&self.table.get(&pipeline)?.render_pipeline);
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.set_pipeline(pipeline);
        Ok(())
    }

    fn draw(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        vertex_count: webgpu::GpuSize32,
        instance_count: Option<webgpu::GpuSize32>,
        first_vertex: Option<webgpu::GpuSize32>,
        first_instance: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        render_pass.draw(
            vertex_count,
            instance_count.unwrap_or(1),
            first_vertex.unwrap_or(0),
            first_instance.unwrap_or(0),
        );
        Ok(())
    }

    fn end(&mut self, render_pass: Resource<webgpu::GpuRenderPassEncoder>) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.end();
        Ok(())
    }

    fn set_viewport(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        min_depth: f32,
        max_depth: f32,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.set_viewport(x, y, width, height, min_depth, max_depth);
        Ok(())
    }

    fn set_scissor_rect(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        x: webgpu::GpuIntegerCoordinate,
        y: webgpu::GpuIntegerCoordinate,
        width: webgpu::GpuIntegerCoordinate,
        height: webgpu::GpuIntegerCoordinate,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.set_scissor_rect(x, y, width, height);
        Ok(())
    }

    fn set_blend_constant(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        color: webgpu::GpuColor,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.set_blend_constant(color.into());
        Ok(())
    }

    fn set_stencil_reference(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        reference: webgpu::GpuStencilValue,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.set_stencil_reference(reference);
        Ok(())
    }

    fn begin_occlusion_query(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        query_index: webgpu::GpuSize32,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.begin_occlusion_query(query_index);
        Ok(())
    }

    fn end_occlusion_query(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.end_occlusion_query();
        Ok(())
    }

    fn execute_bundles(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        bundles: Vec<Resource<webgpu::GpuRenderBundle>>,
    ) -> wasmtime::Result<()> {
        let render_bundle_ids = bundles
            .iter()
            .map(|bundle| {
                self.table
                    .get(bundle)
                    .map(|bundle| Arc::clone(&bundle.render_bundle))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.execute_bundles(&render_bundle_ids);
        Ok(())
    }

    fn label(
        &mut self,
        resource: Resource<webgpu::GpuRenderPassEncoder>,
    ) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuRenderPassEncoder>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn push_debug_group(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        group_label: String,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.push_debug_group(cap_debug_label(&group_label), 0);
        Ok(())
    }

    fn pop_debug_group(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.pop_debug_group();
        Ok(())
    }

    fn insert_debug_marker(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        marker_label: String,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.insert_debug_marker(cap_debug_label(&marker_label), 0);
        Ok(())
    }

    fn set_bind_group(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        index: webgpu::GpuIndex32,
        bind_group: Option<Resource<webgpu::GpuBindGroup>>,
        dynamic_offsets_data: Option<Vec<webgpu::GpuBufferDynamicOffset>>,
        dynamic_offsets_data_start: Option<webgpu::GpuSize64>,
        dynamic_offsets_data_length: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<Result<(), webgpu::SetBindGroupError>> {
        let bind_group = bind_group
            .map(|bind_group| {
                self.table
                    .get(&bind_group)
                    .map(|bind_group| Arc::clone(&bind_group.bind_group))
            })
            .transpose()?;
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        // https://www.w3.org/TR/webgpu/#programmable-passes
        let dynamic_offsets = match dynamic_offsets(
            dynamic_offsets_data.as_deref(),
            dynamic_offsets_data_start,
            dynamic_offsets_data_length,
        ) {
            Ok(dynamic_offsets) => dynamic_offsets,
            Err(e) => return Ok(Err(e)),
        };

        let dynamic_offsets = cap_dynamic_offsets(dynamic_offsets, render_pass.device().limits());
        render_pass.set_bind_group(index, bind_group, dynamic_offsets);
        Ok(Ok(()))
    }

    fn set_index_buffer(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        buffer: Resource<webgpu::GpuBuffer>,
        index_format: webgpu::GpuIndexFormat,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let buffer = Arc::clone(&self.table.get(&buffer)?.buffer);
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.set_index_buffer(
            buffer,
            index_format.into(),
            // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
            offset.unwrap_or(0),
            size,
        );
        Ok(())
    }

    fn set_vertex_buffer(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        slot: webgpu::GpuIndex32,
        buffer: Option<Resource<webgpu::GpuBuffer>>,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<()> {
        let buffer = buffer
            .map(|buffer| self.table.get(&buffer))
            .transpose()?
            .map(|buffer| Arc::clone(&buffer.buffer));
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.set_vertex_buffer(
            slot,
            buffer,
            // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
            offset.unwrap_or(0),
            size,
        );
        Ok(())
    }

    fn draw_indexed(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        index_count: webgpu::GpuSize32,
        instance_count: Option<webgpu::GpuSize32>,
        first_index: Option<webgpu::GpuSize32>,
        base_vertex: Option<webgpu::GpuSignedOffset32>,
        first_instance: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<()> {
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.draw_indexed(
            index_count,
            // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
            instance_count.unwrap_or(1),
            first_index.unwrap_or(0),
            base_vertex.unwrap_or(0),
            first_instance.unwrap_or(0),
        );
        Ok(())
    }

    fn draw_indirect(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = Arc::clone(&self.table.get(&indirect_buffer)?.buffer);
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.draw_indirect(indirect_buffer, indirect_offset);
        Ok(())
    }

    fn draw_indexed_indirect(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = Arc::clone(&self.table.get(&indirect_buffer)?.buffer);
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        render_pass.draw_indexed_indirect(indirect_buffer, indirect_offset);
        Ok(())
    }

    fn set_immediates(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
        range_offset: u32,
        data: Vec<u8>,
        data_offset: Option<u64>,
        data_size: Option<u64>,
    ) -> wasmtime::Result<()> {
        let contents = immediates_contents(&data, data_offset, data_size)?;
        let render_pass = &mut self.table.get_mut(&render_pass)?.render_pass;
        let contents = cap_immediates(contents, render_pass.device().limits().max_immediate_size);
        render_pass.set_immediates(range_offset, contents);
        Ok(())
    }

    fn drop(
        &mut self,
        render_pass: Resource<webgpu::GpuRenderPassEncoder>,
    ) -> wasmtime::Result<()> {
        self.table.delete(render_pass)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuUncapturedErrorEvent for WasiWebGpuCtx<'a> {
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
    fn label(&mut self, resource: Resource<webgpu::GpuRenderBundle>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuRenderBundle>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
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
        let pipeline = Arc::clone(&self.table.get(&pipeline)?.compute_pipeline);
        let compute_pass = &mut self.table.get_mut(&compute_pass)?.compute_pass;
        compute_pass.set_pipeline(pipeline);
        Ok(())
    }

    fn dispatch_workgroups(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        workgroup_count_x: webgpu::GpuSize32,
        workgroup_count_y: Option<webgpu::GpuSize32>,
        workgroup_count_z: Option<webgpu::GpuSize32>,
    ) -> wasmtime::Result<()> {
        let compute_pass = &mut self.table.get_mut(&compute_pass)?.compute_pass;
        // https://www.w3.org/TR/webgpu/#gpucomputepassencoder
        compute_pass.dispatch_workgroups(
            workgroup_count_x,
            workgroup_count_y.unwrap_or(1),
            workgroup_count_z.unwrap_or(1),
        );
        Ok(())
    }

    fn dispatch_workgroups_indirect(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = Arc::clone(&self.table.get(&indirect_buffer)?.buffer);
        let compute_pass = &mut self.table.get_mut(&compute_pass)?.compute_pass;
        compute_pass.dispatch_workgroups_indirect(indirect_buffer, indirect_offset);
        Ok(())
    }

    fn end(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
    ) -> wasmtime::Result<()> {
        let compute_pass = &mut self.table.get_mut(&compute_pass)?.compute_pass;
        compute_pass.end();
        Ok(())
    }

    fn label(
        &mut self,
        resource: Resource<webgpu::GpuComputePassEncoder>,
    ) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuComputePassEncoder>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn push_debug_group(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        group_label: String,
    ) -> wasmtime::Result<()> {
        let compute_pass = &mut self.table.get_mut(&compute_pass)?.compute_pass;
        compute_pass.push_debug_group(cap_debug_label(&group_label), 0);
        Ok(())
    }

    fn pop_debug_group(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
    ) -> wasmtime::Result<()> {
        let compute_pass = &mut self.table.get_mut(&compute_pass)?.compute_pass;
        compute_pass.pop_debug_group();
        Ok(())
    }

    fn insert_debug_marker(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        label: String,
    ) -> wasmtime::Result<()> {
        let compute_pass = &mut self.table.get_mut(&compute_pass)?.compute_pass;
        compute_pass.insert_debug_marker(cap_debug_label(&label), 0);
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
            .map(|bind_group| {
                self.table
                    .get(&bind_group)
                    .map(|bind_group| Arc::clone(&bind_group.bind_group))
            })
            .transpose()?;
        let compute_pass = &mut self.table.get_mut(&compute_pass)?.compute_pass;
        // https://www.w3.org/TR/webgpu/#programmable-passes

        let dynamic_offsets = match dynamic_offsets(
            dynamic_offsets_data.as_deref(),
            dynamic_offsets_data_start,
            dynamic_offsets_data_length,
        ) {
            Ok(dynamic_offsets) => dynamic_offsets,
            Err(e) => return Ok(Err(e)),
        };

        let dynamic_offsets = cap_dynamic_offsets(dynamic_offsets, compute_pass.device().limits());
        compute_pass.set_bind_group(index, bind_group, dynamic_offsets);
        Ok(Ok(()))
    }

    fn set_immediates(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
        range_offset: u32,
        data: Vec<u8>,
        data_offset: Option<u64>,
        data_size: Option<u64>,
    ) -> wasmtime::Result<()> {
        let contents = immediates_contents(&data, data_offset, data_size)?;
        let compute_pass = &mut self.table.get_mut(&compute_pass)?.compute_pass;
        let contents = cap_immediates(contents, compute_pass.device().limits().max_immediate_size);
        compute_pass.set_immediates(range_offset, contents);
        Ok(())
    }

    fn drop(
        &mut self,
        compute_pass: Resource<webgpu::GpuComputePassEncoder>,
    ) -> wasmtime::Result<()> {
        self.table.delete(compute_pass)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuCompilationMessage for WasiWebGpuCtx<'a> {
    fn message(
        &mut self,
        message: Resource<webgpu::GpuCompilationMessage>,
    ) -> wasmtime::Result<String> {
        Ok(self.table.get(&message)?.message.clone())
    }

    fn type_(
        &mut self,
        message: Resource<webgpu::GpuCompilationMessage>,
    ) -> wasmtime::Result<webgpu::GpuCompilationMessageType> {
        Ok(self.table.get(&message)?.message_type)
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
        self.table.get(&query_set)?.query_set.destroy();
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

    fn label(&mut self, resource: Resource<webgpu::GpuQuerySet>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuQuerySet>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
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
        let label = descriptor
            .as_ref()
            .and_then(|d| d.label.as_deref())
            .unwrap_or("")
            .to_owned();
        let descriptor = descriptor
            .map(|d| d.to_core(self.table))
            .unwrap_or(wgpu_types::RenderBundleDescriptor::default());
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        let render_bundle = bundle_encoder.finish(&descriptor);
        Ok(self.table.push(RenderBundle {
            label,
            render_bundle,
        })?)
    }

    fn label(
        &mut self,
        resource: Resource<webgpu::GpuRenderBundleEncoder>,
    ) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuRenderBundleEncoder>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn push_debug_group(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        group_label: String,
    ) -> wasmtime::Result<()> {
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        bundle_encoder.push_debug_group(cap_debug_label(&group_label));
        Ok(())
    }

    fn pop_debug_group(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
    ) -> wasmtime::Result<()> {
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        bundle_encoder.pop_debug_group();
        Ok(())
    }

    fn insert_debug_marker(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        marker_label: String,
    ) -> wasmtime::Result<()> {
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        bundle_encoder.insert_debug_marker(cap_debug_label(&marker_label));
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
        let bind_group = bind_group
            .map(|bind_group| {
                self.table
                    .get(&bind_group)
                    .map(|bind_group| Arc::clone(&bind_group.bind_group))
            })
            .transpose()?;
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;

        // https://www.w3.org/TR/webgpu/#programmable-passes
        let dynamic_offsets = match dynamic_offsets(
            dynamic_offsets_data.as_deref(),
            dynamic_offsets_data_start,
            dynamic_offsets_data_length,
        ) {
            Ok(dynamic_offsets) => dynamic_offsets,
            Err(e) => return Ok(Err(e)),
        };

        let dynamic_offsets =
            cap_dynamic_offsets(dynamic_offsets, bundle_encoder.device().limits());
        bundle_encoder.set_bind_group(index, bind_group, dynamic_offsets);
        Ok(Ok(()))
    }

    fn set_pipeline(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        pipeline: Resource<RenderPipeline>,
    ) -> wasmtime::Result<()> {
        let pipeline = Arc::clone(&self.table.get(&pipeline)?.render_pipeline);
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        bundle_encoder.set_pipeline(pipeline);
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
        let buffer = Arc::clone(&self.table.get(&buffer)?.buffer);
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        bundle_encoder.set_index_buffer(buffer, index_format.into(), offset.unwrap_or(0), size);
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
        let buffer = buffer
            .map(|buffer| self.table.get(&buffer))
            .transpose()?
            .map(|buffer| Arc::clone(&buffer.buffer));
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        bundle_encoder.set_vertex_buffer(slot, buffer, offset.unwrap_or(0), size);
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
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        bundle_encoder.draw(
            vertex_count,
            instance_count.unwrap_or(1),
            first_vertex.unwrap_or(0),
            first_instance.unwrap_or(0),
        );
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
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        // https://www.w3.org/TR/webgpu/#gpurendercommandsmixin
        bundle_encoder.draw_indexed(
            index_count,
            instance_count.unwrap_or(1),
            first_index.unwrap_or(0),
            base_vertex.unwrap_or(0),
            first_instance.unwrap_or(0),
        );
        Ok(())
    }

    fn draw_indirect(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = Arc::clone(&self.table.get(&indirect_buffer)?.buffer);
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        bundle_encoder.draw_indirect(indirect_buffer, indirect_offset);
        Ok(())
    }

    fn draw_indexed_indirect(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        indirect_buffer: Resource<webgpu::GpuBuffer>,
        indirect_offset: webgpu::GpuSize64,
    ) -> wasmtime::Result<()> {
        let indirect_buffer = Arc::clone(&self.table.get(&indirect_buffer)?.buffer);
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        bundle_encoder.draw_indexed_indirect(indirect_buffer, indirect_offset);
        Ok(())
    }

    fn set_immediates(
        &mut self,
        bundle_encoder: Resource<webgpu::GpuRenderBundleEncoder>,
        range_offset: u32,
        data: Vec<u8>,
        data_offset: Option<u64>,
        data_size: Option<u64>,
    ) -> wasmtime::Result<()> {
        let contents = immediates_contents(&data, data_offset, data_size)?;
        let bundle_encoder = &mut self.table.get_mut(&bundle_encoder)?.render_bundle_encoder;
        let contents = cap_immediates(
            contents,
            bundle_encoder.device().limits().max_immediate_size,
        );
        bundle_encoder.set_immediates(range_offset, contents);
        Ok(())
    }

    fn drop(&mut self, encoder: Resource<webgpu::GpuRenderBundleEncoder>) -> wasmtime::Result<()> {
        self.table.delete(encoder)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuComputePipeline for WasiWebGpuCtx<'a> {
    fn label(
        &mut self,
        resource: Resource<webgpu::GpuComputePipeline>,
    ) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuComputePipeline>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn get_bind_group_layout(
        &mut self,
        compute_pipeline: Resource<webgpu::GpuComputePipeline>,
        index: u32,
    ) -> wasmtime::Result<Resource<webgpu::GpuBindGroupLayout>> {
        let bind_group_layout = self
            .table
            .get(&compute_pipeline)?
            .compute_pipeline
            .get_bind_group_layout(index);
        // https://www.w3.org/TR/webgpu/#dom-gpuobjectbase-label
        // From the spec:
        // > Two GPUObjectBase "wrapper" objects have completely separate label states, even if they refer to the same underlying object (for example returned by getBindGroupLayout()). The label property will not change except by being set from JavaScript.
        Ok(self.table.push(BindGroupLayout {
            label: String::new(),
            bind_group_layout,
        })?)
    }

    fn drop(&mut self, pipeline: Resource<webgpu::GpuComputePipeline>) -> wasmtime::Result<()> {
        self.table.delete(pipeline)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuBindGroup for WasiWebGpuCtx<'a> {
    fn label(&mut self, resource: Resource<webgpu::GpuBindGroup>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuBindGroup>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn drop(&mut self, bind_group: Resource<webgpu::GpuBindGroup>) -> wasmtime::Result<()> {
        self.table.delete(bind_group)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuPipelineLayout for WasiWebGpuCtx<'a> {
    fn label(&mut self, resource: Resource<webgpu::GpuPipelineLayout>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuPipelineLayout>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn drop(&mut self, layout: Resource<webgpu::GpuPipelineLayout>) -> wasmtime::Result<()> {
        self.table.delete(layout)?;
        Ok(())
    }
}
impl<'a> webgpu::HostGpuBindGroupLayout for WasiWebGpuCtx<'a> {
    fn label(
        &mut self,
        resource: Resource<webgpu::GpuBindGroupLayout>,
    ) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuBindGroupLayout>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn drop(&mut self, layout: Resource<webgpu::GpuBindGroupLayout>) -> wasmtime::Result<()> {
        self.table.delete(layout)?;
        Ok(())
    }
}

impl<'a> webgpu::HostGpuSampler for WasiWebGpuCtx<'a> {
    fn label(&mut self, resource: Resource<webgpu::GpuSampler>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuSampler>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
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
        Ok(buffer.buffer.size())
    }

    fn usage(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
    ) -> wasmtime::Result<webgpu::GpuBufferUsage> {
        let buffer = self.table.get(&buffer)?;
        Ok(buffer.buffer.usage().try_into().unwrap())
    }

    fn map_state(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
    ) -> wasmtime::Result<webgpu::GpuBufferMapState> {
        let buffer = self.table.get(&buffer)?;
        Ok((&buffer.map_state).into())
    }

    fn get_mapped_range_get_with_copy(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<Result<Vec<u8>, webgpu::GetMappedRangeError>> {
        let mapped_range = match mapped_range_in_table(self.table, &buffer, offset, size)? {
            Ok(mapped_range) => mapped_range,
            Err(e) => return Ok(Err(e)),
        };
        let mapped_range = self.table.get(&mapped_range)?;
        Ok(mapped_range.get_with_copy())
    }

    fn get_mapped_range_set_with_copy(
        &mut self,
        buffer: Resource<webgpu::GpuBuffer>,
        data: Vec<u8>,
        offset: Option<webgpu::GpuSize64>,
        size: Option<webgpu::GpuSize64>,
    ) -> wasmtime::Result<Result<(), webgpu::GetMappedRangeError>> {
        let mapped_range = match mapped_range_in_table(self.table, &buffer, offset, size)? {
            Ok(mapped_range) => mapped_range,
            Err(e) => return Ok(Err(e)),
        };
        let mapped_range = self.table.get_mut(&mapped_range)?;
        Ok(mapped_range.set_with_copy(&data))
    }

    fn unmap(
        &mut self,
        buffer_resource: Resource<webgpu::GpuBuffer>,
    ) -> wasmtime::Result<Result<(), webgpu::UnmapError>> {
        let buffer = self.table.get_mut(&buffer_resource)?;
        // The guest's writes are in `contents`, so they're copied into wgpu-core's mapping before it's unmapped.
        if let MapState::Mapped {
            mapped_range,
            map_mode: wgpu_types::MapMode::Write,
            ..
        } = &buffer.map_state
        {
            match buffer.buffer.get_mapped_range(
                mapped_range.start,
                Some(mapped_range.end - mapped_range.start),
            ) {
                Ok(mapping) => {
                    let Some(contents) = &buffer.contents else {
                        bail!("a valid buffer mapped for writing has no contents");
                    };
                    mapping.write_slice().copy_from_slice(
                        &contents.lock().unwrap()
                            [mapped_range.start as usize..mapped_range.end as usize],
                    );
                }
                // https://www.w3.org/TR/webgpu/#dom-gpubuffer-unmap
                // From the spec:
                // > If any of the following conditions are unsatisfied, return.
                // >  - this is valid to use with this.[[device]].
                // So an invalid buffer, or one destroyed by its device being destroyed or lost, is skipped.
                // `NotMapped` is skipped too: `map_async` sets `Mapped` even if an `unmap` cancelled the map before it resolved, so wgpu-core may have no mapping to write to.
                Err(
                    wgpu_core::resource::BufferAccessError::InvalidResource(_)
                    | wgpu_core::resource::BufferAccessError::DestroyedResource(_)
                    | wgpu_core::resource::BufferAccessError::NotMapped,
                ) => {}
                Err(e) => return Err(e.into()),
            }
        }
        // https://www.w3.org/TR/webgpu/#dom-gpubuffer-unmap
        // From the spec:
        // > 2. If this.[[mapping]] is null:
        // >  1. Return.
        // So unmapping a buffer that isn't mapped does nothing.
        buffer.buffer.unmap();
        if !buffer
            .buffer
            .usage()
            .contains(wgpu_types::BufferUsages::MAP_WRITE)
        {
            // can only be mapped-at-creation
            buffer.contents = None;
        }
        detach_mapped_ranges(self.table, &buffer_resource)?;
        Ok(Ok(()))
    }

    fn destroy(&mut self, buffer: Resource<webgpu::GpuBuffer>) -> wasmtime::Result<()> {
        // https://www.w3.org/TR/webgpu/#dom-gpubuffer-destroy
        // From the spec:
        // > 1. Call this.unmap().
        // wgpu-core unmaps the buffer, aborting any pending map, but the map state is tracked here.
        detach_mapped_ranges(self.table, &buffer)?;
        let buffer = self.table.get_mut(&buffer)?;
        buffer.buffer.destroy();
        buffer.contents = None;
        Ok(())
    }

    fn label(&mut self, resource: Resource<webgpu::GpuBuffer>) -> wasmtime::Result<String> {
        Ok(self.table.get(&resource)?.label.clone())
    }

    fn set_label(
        &mut self,
        resource: Resource<webgpu::GpuBuffer>,
        label: String,
    ) -> wasmtime::Result<()> {
        self.table.get_mut(&resource)?.label = label;
        Ok(())
    }

    fn drop(&mut self, buffer: Resource<webgpu::GpuBuffer>) -> wasmtime::Result<()> {
        detach_mapped_ranges(self.table, &buffer)?;
        self.table.delete(buffer)?;
        Ok(())
    }
}

// TODO: #85 once `get-mapped-range` returns a resource, bypass this function by calling `Buffer::get_mapped_range` directly
fn mapped_range_in_table(
    table: &mut ResourceTable,
    buffer_resource: &Resource<webgpu::GpuBuffer>,
    offset: Option<webgpu::GpuSize64>,
    size: Option<webgpu::GpuSize64>,
) -> wasmtime::Result<Result<Resource<MappedRange>, webgpu::GetMappedRangeError>> {
    let buffer = table.get(buffer_resource)?;
    let mapped_range = match buffer.get_mapped_range(offset, size)? {
        Ok(mapped_range) => mapped_range,
        Err(e) => return Ok(Err(e)),
    };
    let MapState::Mapped {
        used_ranges: mapped_ranges,
        ..
    } = &buffer.map_state
    else {
        bail!("the buffer has a mapped range but isn't mapped");
    };
    let Some(range) = mapped_range.range() else {
        bail!("a new mapped range is detached");
    };
    for existing in mapped_ranges {
        let Some(existing_range) = table.get(existing)?.range() else {
            continue;
        };

        // Lets the exact same range be mapped more than once, but overlapping rainges fail. See https://github.com/WebAssembly/wasi-webgpu/issues/85#issuecomment-8200142451

        if existing_range == range {
            return Ok(Ok(Resource::new_borrow(existing.rep())));
        }
        if existing_range.start < range.end && range.start < existing_range.end {
            return Ok(Err(webgpu::GetMappedRangeError {
                kind: webgpu::GetMappedRangeErrorKind::OperationError,
                message: format!(
                    "range {range:?} overlaps the mapped range {existing_range:?} without being equal to it"
                ),
            }));
        }
    }
    let mapped_range = table.push_child(mapped_range, buffer_resource)?;
    // `Resource` isn't `Clone`, and `mapped_ranges` needs the owned handle since `ResourceTable::delete` requires owned, so the caller gets a borrow.
    let borrow = Resource::new_borrow(mapped_range.rep());
    let buffer = table.get_mut(buffer_resource)?;
    let MapState::Mapped {
        used_ranges: mapped_ranges,
        ..
    } = &mut buffer.map_state
    else {
        bail!("the buffer has a mapped range but isn't mapped");
    };
    mapped_ranges.push(mapped_range);
    Ok(Ok(borrow))
}

/// Sets the buffer's map state to unmapped, and detaches its mapped ranges.
fn detach_mapped_ranges(
    table: &mut ResourceTable,
    buffer: &Resource<webgpu::GpuBuffer>,
) -> wasmtime::Result<()> {
    let buffer = table.get_mut(buffer)?;
    if let MapState::Mapped {
        used_ranges: mapped_ranges,
        ..
    } = mem::replace(&mut buffer.map_state, MapState::Unmapped)
    {
        for mapped_range in mapped_ranges {
            // TODO: #85 once `get-mapped-range` returns a resource, the guest holds the mapped ranges, so set each to `Detached` and call `remove_child` on it instead.
            table.delete(mapped_range)?;
        }
    }
    Ok(())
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
                wgpu_types::MapMode::Read
            } else if mode == webgpu::GpuMapMode::WRITE {
                wgpu_types::MapMode::Write
            } else {
                // TODO: also generate a validation error.
                return Ok(Err(operation_error(
                    "map mode must contain exactly one of READ or WRITE".to_string(),
                )));
            };
            let (sender, receiver) = oneshot::channel();
            let callback: wgpu_core::resource::BufferMapCallback = Box::new(move |result| {
                let _ = sender.send(result);
            });
            // If wgpu-core rejects the map right away, it reports the error to the device and also passes it to the callback, so it's handled below with the rest.
            let pending = buffer
                .buffer
                .map_async(mode, offset, size, Some(callback))
                .is_some();
            if pending {
                buffer.map_state = MapState::Pending;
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
                Ok(Ok(mode)) => {
                    let size = size.unwrap_or(buffer.buffer.size().saturating_sub(offset));
                    buffer.map_state = MapState::Mapped {
                        mapped_range: offset..offset + size,
                        map_mode: mode,
                        used_ranges: Vec::new(),
                    };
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
                        buffer.map_state = MapState::Unmapped;
                    }
                    Err(abort_error(e.to_string()))
                }
                // The callback was dropped without being called, so the map can't complete.
                Err(e) => {
                    if pending {
                        buffer.map_state = MapState::Unmapped;
                    }
                    Err(abort_error(e.to_string()))
                }
                // https://www.w3.org/TR/webgpu/#dom-gpubuffer-mapasync
                // From the spec:
                // > Otherwise:
                // >  Reject p with an OperationError.
                Ok(Err(e)) => {
                    if pending {
                        buffer.map_state = MapState::Unmapped;
                    }
                    Err(operation_error(e.to_string()))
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
                .request_adapter(&options, wgpu_types::Backends::all());
            Ok(match adapter {
                Ok(adapter) => {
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
    // TODO: more real values here
    // take ideas from https://bugzilla.mozilla.org/show_bug.cgi?id=1831994
    // keep an eye on https://github.com/gfx-rs/wgpu/issues/8649
    fn vendor(
        &mut self,
        adapter_info: Resource<webgpu::GpuAdapterInfo>,
    ) -> wasmtime::Result<String> {
        let adapter_info = self.table.get(&adapter_info)?;
        Ok(adapter_info.vendor.to_string())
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
        Ok(adapter_info.device.to_string())
    }

    fn description(
        &mut self,
        _adapter_info: Resource<webgpu::GpuAdapterInfo>,
    ) -> wasmtime::Result<String> {
        // TODO: implement real description
        Ok(String::new())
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
                features.contains(wgpu_types::Features::CORE_FEATURES_AND_LIMITS)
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
                features.contains(wgpu_types::Features::TEXTURE_COMPONENT_SWIZZLE)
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
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_storage_buffers_in_vertex_stage)
    }

    fn max_storage_buffers_in_fragment_stage(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_storage_buffers_in_fragment_stage)
    }

    fn max_storage_textures_in_vertex_stage(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_storage_textures_in_vertex_stage)
    }

    fn max_storage_textures_in_fragment_stage(
        &mut self,
        limits: Resource<webgpu::GpuSupportedLimits>,
    ) -> wasmtime::Result<u32> {
        let limits = self.table.get(&limits)?;
        Ok(limits.max_storage_textures_in_fragment_stage)
    }

    fn drop(&mut self, limits: Resource<webgpu::GpuSupportedLimits>) -> wasmtime::Result<()> {
        self.table.delete(limits)?;
        Ok(())
    }
}

// From the spec:
// > If pipeline creation fails, the returned Promise rejects with an GPUPipelineError. (A GPUError is not dispatched to the device.)
// https://www.w3.org/TR/webgpu/#dom-gpudevice-createcomputepipelineasync
fn create_pipeline_error<E: WebGpuError + fmt::Display>(error: E) -> webgpu::CreatePipelineError {
    let reason = match error.webgpu_error_type() {
        ErrorType::Validation => webgpu::GpuPipelineErrorReason::Validation,
        ErrorType::Internal => webgpu::GpuPipelineErrorReason::Internal,
        ErrorType::DeviceLost => {
            // From the spec:
            // > If pipeline is valid or this is lost:
            // >  1. Resolve promise with pipeline.
            // wgpu-core's `create_*_pipeline_or_error` already does this, returning an invalid pipeline instead of a device-lost error, so this is never reached.
            webgpu::GpuPipelineErrorReason::Internal
        }
        ErrorType::OutOfMemory => {
            // spec has no out-of-memory reason, so treat as internal
            webgpu::GpuPipelineErrorReason::Internal
        }
    };
    webgpu::CreatePipelineError {
        kind: webgpu::CreatePipelineErrorKind::GpuPipelineError(reason),
        message: error.to_string(),
    }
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

/// Selects the bytes of `data` that `set-immediates` writes.
fn immediates_contents(
    data: &[u8],
    data_offset: Option<u64>,
    data_size: Option<u64>,
) -> wasmtime::Result<&[u8]> {
    // https://www.w3.org/TR/webgpu/#dom-gpubindingcommandsmixin-setimmediates
    // From the spec:
    // > 4. If any of the following conditions are unsatisfied, throw an OperationError and return.
    // >  - contentsSize ≥ 0.
    // >  - dataOffset + contentsSize ≤ dataElementCount.
    // >  - contentsSize, converted to bytes, is a multiple of 4.
    //
    // `set-immediates` can't return an `OperationError` yet, so invalid contents trap.
    // TODO: return OperationError once able to
    let contents = usize::try_from(data_offset.unwrap_or(0))
        .ok()
        .and_then(|start| data.get(start..))
        .and_then(|rest| match data_size {
            None => Some(rest),
            Some(size) => rest.get(..usize::try_from(size).ok()?),
        });
    let Some(contents) = contents else {
        let data_offset = data_offset.unwrap_or(0);
        match data_size {
            Some(size) => bail!(
                "OperationError: data-offset {data_offset} + data-size {size} is out of range for data of length {}",
                data.len()
            ),
            None => bail!(
                "OperationError: data-offset {data_offset} is out of range for data of length {}",
                data.len()
            ),
        }
    };
    // wgpu-core's `RenderBundleEncoder::set_immediates` asserts this instead of reporting an error.
    if contents.len() % 4 != 0 {
        bail!(
            "OperationError: immediates size {} is not a multiple of 4 bytes",
            contents.len()
        );
    }
    Ok(contents)
}

/// Shortens `contents` so wgpu-core never stores guest-sized immediates.
///
/// wgpu-core copies all of `contents` into the pass and checks `maxImmediateSize` only at `end` or `finish`, so a guest could grow host memory without limit. Contents longer than the limit fail that check whatever the range offset, and so does the smallest multiple of 4 above the limit, with the same validation error.
///
/// `contents` must be a multiple of 4 bytes, as `immediates_contents` checks.
fn cap_immediates(contents: &[u8], max_immediate_size: u32) -> &[u8] {
    let limit = max_immediate_size as usize;
    if contents.len() <= limit {
        return contents;
    }
    &contents[..(limit / 4 + 1) * 4]
}

/// Shortens `dynamic_offsets` so wgpu-core never stores a guest-sized list.
///
/// wgpu-core copies every offset into the pass and checks their count against the bind group only at `end` or `finish`, so a guest could grow host memory without limit. Creating a bind group layout fails if it has more dynamic bindings than these two limits allow, so a longer list fails that check for any bind group, and so does a list one longer than the limits, with the same validation error.
fn cap_dynamic_offsets<'a>(
    dynamic_offsets: &'a [webgpu::GpuBufferDynamicOffset],
    limits: &wgpu_types::Limits,
) -> &'a [webgpu::GpuBufferDynamicOffset] {
    let cap = limits.max_dynamic_uniform_buffers_per_pipeline_layout as usize
        + limits.max_dynamic_storage_buffers_per_pipeline_layout as usize
        + 1;
    &dynamic_offsets[..dynamic_offsets.len().min(cap)]
}

/// Shortens `data` so wgpu-core never stores a guest-sized write that doesn't fit in the buffer.
///
/// wgpu-core copies all of `data` into a staging buffer before checking that it fits, and keeps the staging buffer until the next submit even when that check fails, so a guest could grow host memory without limit. Data that doesn't fit after `buffer_offset` fails that check, and so does the smallest multiple of 4 that doesn't fit, with the same validation error.
///
/// `data` must be a multiple of 4 bytes, as `write_buffer_with_copy` checks.
fn cap_write_buffer(data: &[u8], buffer_offset: u64, buffer_size: u64) -> &[u8] {
    let room = buffer_size.saturating_sub(buffer_offset);
    if data.len() as u64 <= room {
        return data;
    }
    // `room` is less than `data.len()` here, so it fits in a `usize`.
    let room = room as usize;
    &data[..(room / 4 + 1) * 4]
}

/// The longest debug group or marker label passed to wgpu-core, in bytes.
const MAX_DEBUG_LABEL_LEN: usize = 1024;

/// Shortens `label` to `MAX_DEBUG_LABEL_LEN` bytes, at a char boundary.
///
/// wgpu-core stores every debug group and marker label until the encoder finishes, and the spec sets no length limit, so a guest could grow host memory without limit.
///
/// https://www.w3.org/TR/webgpu/#debug-markers
/// From the spec:
/// > Like object labels, these labels have no required behavior, but may be shown in error messages and browser developer tools, and may be passed to native API backends.
fn cap_debug_label(label: &str) -> &str {
    &label[..label.floor_char_boundary(MAX_DEBUG_LABEL_LEN)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{error::ErrorHandler, types::CompilationMessage};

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

    #[test]
    fn immediates_contents_in_range() {
        let data: Vec<u8> = (0..16).collect();
        for (data_offset, data_size, expected) in [
            (None, None, &data[..]),
            (Some(4), None, &data[4..]),
            (Some(4), Some(8), &data[4..12]),
            (None, Some(0), &data[..0]),
            (Some(16), None, &data[16..]),
        ] {
            assert_eq!(
                immediates_contents(&data, data_offset, data_size).unwrap(),
                expected,
                "{data_offset:?}/{data_size:?}"
            );
        }
    }

    #[test]
    fn immediates_contents_out_of_range_or_unaligned() {
        for (len, data_offset, data_size) in [
            // Out of range.
            (16, Some(17), None),
            (16, None, Some(20)),
            (16, Some(8), Some(12)),
            // Values that would overflow `data_offset + data_size`, or truncate as `usize` on 32-bit hosts.
            (16, Some(u64::MAX), None),
            (16, Some(4), Some(u64::MAX)),
            (16, Some(1 << 32), None),
            // Not a multiple of 4 bytes.
            (16, None, Some(3)),
            (16, Some(1), None),
            (15, None, None),
        ] {
            let data = vec![0; len];
            assert!(
                immediates_contents(&data, data_offset, data_size).is_err(),
                "{len}/{data_offset:?}/{data_size:?}"
            );
        }
    }

    #[test]
    fn cap_immediates_stays_over_the_limit() {
        let data = vec![0; 1024];
        // Within the limit: unchanged.
        assert_eq!(cap_immediates(&data[..64], 64).len(), 64);
        assert_eq!(cap_immediates(&data[..0], 0).len(), 0);
        // Over the limit: the smallest multiple of 4 above it.
        assert_eq!(cap_immediates(&data, 64).len(), 68);
        assert_eq!(cap_immediates(&data, 63).len(), 64);
        assert_eq!(cap_immediates(&data, 0).len(), 4);
    }

    #[test]
    fn cap_dynamic_offsets_stays_over_the_limits() {
        let limits = wgpu_types::Limits::default();
        let max = (limits.max_dynamic_uniform_buffers_per_pipeline_layout
            + limits.max_dynamic_storage_buffers_per_pipeline_layout) as usize;
        let offsets = vec![0; 1024];
        assert_eq!(cap_dynamic_offsets(&offsets[..max], &limits).len(), max);
        assert_eq!(cap_dynamic_offsets(&offsets, &limits).len(), max + 1);
    }

    #[test]
    fn cap_write_buffer_stays_outside_the_buffer() {
        let data = vec![0; 1024];
        // Fits: unchanged.
        assert_eq!(cap_write_buffer(&data[..16], 0, 16).len(), 16);
        assert_eq!(cap_write_buffer(&data[..8], 8, 16).len(), 8);
        // Doesn't fit: the smallest multiple of 4 that still doesn't.
        assert_eq!(cap_write_buffer(&data, 0, 16).len(), 20);
        assert_eq!(cap_write_buffer(&data, 8, 16).len(), 12);
        assert_eq!(cap_write_buffer(&data, 0, 15).len(), 16);
        // Offsets past the end, including one that would overflow `buffer_offset + size`.
        assert_eq!(cap_write_buffer(&data, 32, 16).len(), 4);
        assert_eq!(cap_write_buffer(&data, u64::MAX, 16).len(), 4);
        // A buffer size past `usize::MAX` on 32-bit hosts doesn't truncate.
        assert_eq!(cap_write_buffer(&data, 0, u64::MAX).len(), 1024);
    }

    #[test]
    fn cap_debug_label_cuts_at_a_char_boundary() {
        assert_eq!(cap_debug_label("short"), "short");
        let long = "a".repeat(MAX_DEBUG_LABEL_LEN + 10);
        assert_eq!(cap_debug_label(&long).len(), MAX_DEBUG_LABEL_LEN);
        // A 2-byte char across the limit is dropped whole.
        let straddling = format!("{}é", "a".repeat(MAX_DEBUG_LABEL_LEN - 1));
        assert_eq!(
            cap_debug_label(&straddling),
            &straddling[..MAX_DEBUG_LABEL_LEN - 1]
        );
    }

    /// Records into a compute pass through the host, then ends the pass and finishes its encoder, returning the validation error, if any.
    fn compute_pass_validation_error(
        instance: &Arc<wgpu_core::instance::Instance>,
        device: &Device,
        table: &mut wasmtime::component::ResourceTable,
        record: impl FnOnce(
            &mut WasiWebGpuCtx,
            Resource<webgpu::GpuComputePassEncoder>,
        ) -> wasmtime::Result<()>,
    ) -> Option<webgpu::GpuError> {
        let encoder = device
            .device
            .create_command_encoder(&wgpu_types::CommandEncoderDescriptor::default());
        let pass = encoder.begin_compute_pass(&wgpu_core::command::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        let pass = table
            .push(ComputePassEncoder {
                compute_pass: pass,
                label: String::new(),
            })
            .unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance,
            table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        validation_error(&device.error_handler, || {
            record(&mut ctx, Resource::new_borrow(pass.rep()))?;
            webgpu::HostGpuComputePassEncoder::end(&mut ctx, Resource::new_borrow(pass.rep()))?;
            encoder.finish(&wgpu_types::CommandBufferDescriptor::default());
            Ok(())
        })
    }

    #[test]
    fn oversized_immediates_are_still_a_validation_error() {
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        // The noop device's `maxImmediateSize` is 0, so only empty immediates are valid.
        for (len, invalid) in [(0, false), (1 << 20, true)] {
            let err = compute_pass_validation_error(&instance, &device, &mut table, |ctx, pass| {
                webgpu::HostGpuComputePassEncoder::set_immediates(
                    ctx,
                    pass,
                    0,
                    vec![0; len],
                    None,
                    None,
                )
            });
            assert_eq!(err.is_some(), invalid, "{len}: {err:?}");
        }
    }

    #[test]
    fn too_many_dynamic_offsets_are_still_a_validation_error() {
        let (instance, device) = noop_device();
        let layout = device.device.create_bind_group_layout(
            &wgpu_core::binding_model::BindGroupLayoutDescriptor {
                label: None,
                entries: std::borrow::Cow::Owned(Vec::<wgpu_types::BindGroupLayoutEntry>::new()),
            },
        );
        let bind_group =
            device
                .device
                .create_bind_group(&wgpu_core::binding_model::BindGroupDescriptor {
                    label: None,
                    layout,
                    entries: std::borrow::Cow::Owned(vec![]),
                });
        let mut table = wasmtime::component::ResourceTable::new();
        let bind_group = table
            .push(BindGroup {
                bind_group,
                label: String::new(),
            })
            .unwrap();
        // The bind group has no dynamic bindings, so only an empty list is valid.
        for (len, invalid) in [(0, false), (1 << 20, true)] {
            let err = compute_pass_validation_error(&instance, &device, &mut table, |ctx, pass| {
                webgpu::HostGpuComputePassEncoder::set_bind_group(
                    ctx,
                    pass,
                    0,
                    Some(Resource::new_borrow(bind_group.rep())),
                    Some(vec![0; len]),
                    None,
                    None,
                )?
                .unwrap();
                Ok(())
            });
            assert_eq!(err.is_some(), invalid, "{len}: {err:?}");
        }
    }

    #[test]
    fn oversized_write_buffer_is_still_a_validation_error() {
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table
            .push(new_buffer(
                &device,
                wgpu_types::BufferUsages::COPY_DST,
                false,
            ))
            .unwrap();
        let error_handler = &device.error_handler;
        let queue = table
            .push(Queue {
                queue: Arc::clone(&device.queue),
                label: Arc::clone(&device.queue_label),
            })
            .unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let mut write = |buffer_offset, len| {
            webgpu::HostGpuQueue::write_buffer_with_copy(
                &mut ctx,
                Resource::new_borrow(queue.rep()),
                Resource::new_borrow(buffer.rep()),
                buffer_offset,
                vec![0; len],
                None,
                None,
            )
            .map(|result| result.unwrap())
        };

        assert!(validation_error(error_handler, || write(0, 16)).is_none());
        // Overruns the 16 byte buffer from its start, from inside it, and from past its end.
        assert!(validation_error(error_handler, || write(0, 1 << 20)).is_some());
        assert!(validation_error(error_handler, || write(8, 1 << 20)).is_some());
        assert!(validation_error(error_handler, || write(32, 1 << 20)).is_some());
    }

    fn noop_device() -> (Arc<wgpu_core::instance::Instance>, Device) {
        let instance = wgpu_core::instance::Instance::new(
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
        );
        let adapter = instance
            .request_adapter(
                &wgpu_types::RequestAdapterOptions::default(),
                wgpu_types::Backends::NOOP,
            )
            .unwrap();
        let (device, queue) = adapter
            .request_device(&wgpu_types::DeviceDescriptor::default())
            .unwrap();
        (
            instance,
            Device::new(device, queue, String::new(), String::new()),
        )
    }

    #[test]
    fn queue_handles_share_one_label() {
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let device = table.push(device).unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let first =
            webgpu::HostGpuDevice::queue(&mut ctx, Resource::new_borrow(device.rep())).unwrap();
        let second =
            webgpu::HostGpuDevice::queue(&mut ctx, Resource::new_borrow(device.rep())).unwrap();

        webgpu::HostGpuQueue::set_label(&mut ctx, first, "renamed".to_string()).unwrap();
        let label = webgpu::HostGpuQueue::label(&mut ctx, second).unwrap();
        assert_eq!(label, "renamed");
    }

    #[test]
    fn destroying_a_device_resolves_lost_after_a_poll() {
        use futures::FutureExt;

        let (instance, device) = noop_device();

        device.device.destroy();
        // wgpu only reports the loss from a poll, which is why `destroy` requests one.
        assert!(device.lost.wait().now_or_never().is_none());

        instance.poll_all_devices(false).unwrap();
        let info = device
            .lost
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
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table
            .push(new_buffer(
                &device,
                wgpu_types::BufferUsages::MAP_WRITE,
                false,
            ))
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
    fn using_an_ended_pass_is_a_validation_error() {
        let (instance, device) = noop_device();
        let error_handler = &device.error_handler;
        let encoder = device
            .device
            .create_command_encoder(&wgpu_types::CommandEncoderDescriptor::default());
        let pass = encoder.begin_compute_pass(&wgpu_core::command::ComputePassDescriptor {
            label: None,
            timestamp_writes: None,
        });
        let mut table = wasmtime::component::ResourceTable::new();
        let pass = table
            .push(ComputePassEncoder {
                compute_pass: pass,
                label: String::new(),
            })
            .unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        let borrow = || Resource::<webgpu::GpuComputePassEncoder>::new_borrow(pass.rep());

        let end = |ctx: &mut WasiWebGpuCtx| webgpu::HostGpuComputePassEncoder::end(ctx, borrow());
        let set_bind_group = |ctx: &mut WasiWebGpuCtx| {
            webgpu::HostGpuComputePassEncoder::set_bind_group(
                ctx,
                borrow(),
                0,
                None,
                None,
                None,
                None,
            )?
            .unwrap();
            Ok(())
        };

        assert!(validation_error(error_handler, || end(&mut ctx)).is_none());
        let err = validation_error(error_handler, || set_bind_group(&mut ctx));
        assert!(err.is_some(), "a call after `end` wasn't rejected");
        let err = validation_error(error_handler, || end(&mut ctx));
        assert!(err.is_some(), "the second `end` wasn't rejected");
    }

    /// Creates a 16 byte buffer on `device`, failing the test on a validation error.
    fn new_buffer(
        device: &Device,
        usage: wgpu_types::BufferUsages,
        mapped_at_creation: bool,
    ) -> Buffer {
        let error_handler = &device.error_handler;
        let mut buffer = None;
        let err = validation_error(error_handler, || {
            buffer = Some(device.device.create_buffer(&wgpu_types::BufferDescriptor {
                label: None,
                size: 16,
                usage,
                mapped_at_creation,
            }));
            Ok(())
        });
        assert!(err.is_none(), "{err:?}");
        Buffer::new(buffer.unwrap(), String::new(), mapped_at_creation).unwrap()
    }

    fn invalid_buffer(device: &Device, size: u64) -> Arc<wgpu_core::resource::Buffer> {
        let mut buffer = None;
        let err = validation_error(&device.error_handler, || {
            buffer = Some(device.device.create_buffer(&wgpu_types::BufferDescriptor {
                label: None,
                size,
                usage: wgpu_types::BufferUsages::empty(),
                mapped_at_creation: true,
            }));
            Ok(())
        });
        assert!(err.is_some());
        buffer.unwrap()
    }

    fn mapped_buffer(device: &Device) -> Buffer {
        new_buffer(
            device,
            wgpu_types::BufferUsages::MAP_WRITE | wgpu_types::BufferUsages::COPY_SRC,
            true,
        )
    }

    #[test]
    fn unmap_never_fails() {
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table.push(mapped_buffer(&device)).unwrap();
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

        // An invalid buffer mapped at creation.
        let buffer = ctx
            .table
            .push(Buffer::new(invalid_buffer(&device, 16), String::new(), true).unwrap())
            .unwrap();
        webgpu::HostGpuBuffer::unmap(&mut ctx, Resource::new_borrow(buffer.rep()))
            .unwrap()
            .unwrap();

        // Mapped here, but wgpu-core's mapping is already gone.
        let buffer = ctx.table.push(mapped_buffer(&device)).unwrap();
        ctx.table.get(&buffer).unwrap().buffer.unmap();
        webgpu::HostGpuBuffer::unmap(&mut ctx, Resource::new_borrow(buffer.rep()))
            .unwrap()
            .unwrap();

        // Mapped, then the device is destroyed, and a poll destroys its buffers.
        let buffer = ctx.table.push(mapped_buffer(&device)).unwrap();
        let borrow = || Resource::<Buffer>::new_borrow(buffer.rep());
        device.device.destroy();
        instance.poll_all_devices(false).unwrap();
        webgpu::HostGpuBuffer::unmap(&mut ctx, borrow())
            .unwrap()
            .unwrap();
        assert_eq!(
            webgpu::HostGpuBuffer::map_state(&mut ctx, borrow()).unwrap(),
            webgpu::GpuBufferMapState::Unmapped
        );
    }

    #[test]
    fn an_invalid_buffer_is_mapped_at_creation() {
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table
            .push(Buffer::new(invalid_buffer(&device, 16), String::new(), true).unwrap())
            .unwrap();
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
            Some(8),
        )
        .unwrap()
        .unwrap();
        assert_eq!(range, [1, 2, 3, 4, 0, 0, 0, 0]);

        // Bigger than `maxBufferSize`, which traps.
        let max_buffer_size = device.device.limits().max_buffer_size;
        assert!(Buffer::new(
            invalid_buffer(&device, max_buffer_size + 4),
            String::new(),
            true
        )
        .is_err());
        // Keeps no contents, so it doesn't trap.
        assert!(Buffer::new(
            invalid_buffer(&device, max_buffer_size + 4),
            String::new(),
            false
        )
        .is_ok());
    }

    #[test]
    fn destroy_unmaps() {
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table.push(mapped_buffer(&device)).unwrap();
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
    struct TestPoller(Option<Arc<wgpu_core::instance::Instance>>);

    impl crate::PollNotifier for TestPoller {
        fn notify(&self, _request: crate::PollDevicesRequest) {
            if let Some(instance) = &self.0 {
                instance.poll_all_devices(false).unwrap();
            }
        }
    }

    struct MapAsyncState {
        instance: Arc<wgpu_core::instance::Instance>,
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
        instance: &Arc<wgpu_core::instance::Instance>,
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
        device: &Device,
        usage: wgpu_types::BufferUsages,
        mapped_at_creation: bool,
    ) -> u32 {
        store
            .data_mut()
            .table
            .push(new_buffer(device, usage, mapped_at_creation))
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
        let buffer = store
            .data()
            .table
            .get(&Resource::<Buffer>::new_borrow(buffer))
            .unwrap();
        (&buffer.map_state).into()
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
        let (instance, device) = noop_device();
        let mut store = map_async_store(&instance, true);
        let error_handler = &device.error_handler;
        let read = push_buffer(
            &mut store,
            &device,
            wgpu_types::BufferUsages::MAP_READ,
            false,
        );
        let mapped = push_buffer(
            &mut store,
            &device,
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
        let (instance, device) = noop_device();
        // Never polls, so the map stays pending until it's unmapped.
        let mut store = map_async_store(&instance, false);
        let error_handler = &device.error_handler;
        let buffer = push_buffer(
            &mut store,
            &device,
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
            &device,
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

        device.device.destroy();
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
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table.push(mapped_buffer(&device)).unwrap();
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
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table.push(mapped_buffer(&device)).unwrap();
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

    fn map(store: &mut wasmtime::Store<MapAsyncState>, buffer: u32, mode: webgpu::GpuMapMode) {
        futures::executor::block_on(
            store.run_concurrent(async |accessor| map_async(accessor, buffer, mode).await),
        )
        .unwrap()
        .unwrap();
    }

    fn get_range(store: &mut wasmtime::Store<MapAsyncState>, buffer: u32) -> Vec<u8> {
        webgpu::HostGpuBuffer::get_mapped_range_get_with_copy(
            &mut store.data_mut().webgpu_ctx(),
            Resource::new_borrow(buffer),
            None,
            None,
        )
        .unwrap()
        .unwrap()
    }

    fn set_range(
        store: &mut wasmtime::Store<MapAsyncState>,
        buffer: u32,
        data: Vec<u8>,
        offset: u64,
    ) {
        webgpu::HostGpuBuffer::get_mapped_range_set_with_copy(
            &mut store.data_mut().webgpu_ctx(),
            Resource::new_borrow(buffer),
            data,
            Some(offset),
            None,
        )
        .unwrap()
        .unwrap();
    }

    fn unmap(store: &mut wasmtime::Store<MapAsyncState>, buffer: u32) {
        webgpu::HostGpuBuffer::unmap(
            &mut store.data_mut().webgpu_ctx(),
            Resource::new_borrow(buffer),
        )
        .unwrap()
        .unwrap();
    }

    #[test]
    fn write_mappings_show_the_buffer_contents() {
        let (instance, device) = noop_device();
        let mut store = map_async_store(&instance, true);
        let buffer = push_buffer(
            &mut store,
            &device,
            wgpu_types::BufferUsages::MAP_WRITE | wgpu_types::BufferUsages::COPY_SRC,
            true,
        );

        assert_eq!(get_range(&mut store, buffer), [0; 16]);
        set_range(&mut store, buffer, vec![1, 2, 3, 4], 0);
        unmap(&mut store, buffer);
        map(&mut store, buffer, webgpu::GpuMapMode::WRITE);
        assert_eq!(
            get_range(&mut store, buffer),
            [1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn writes_to_a_read_mapping_are_discarded_at_unmap() {
        let (instance, device) = noop_device();
        let mut store = map_async_store(&instance, true);
        let buffer = push_buffer(
            &mut store,
            &device,
            wgpu_types::BufferUsages::MAP_READ,
            false,
        );

        map(&mut store, buffer, webgpu::GpuMapMode::READ);
        let contents = get_range(&mut store, buffer);
        set_range(&mut store, buffer, vec![1, 2, 3, 4], 0);
        let mut written = contents.clone();
        written[..4].copy_from_slice(&[1, 2, 3, 4]);
        assert_eq!(get_range(&mut store, buffer), written);
        unmap(&mut store, buffer);
        map(&mut store, buffer, webgpu::GpuMapMode::READ);
        assert_eq!(get_range(&mut store, buffer), contents);
    }

    #[test]
    fn contents_of_a_buffer_mapped_at_creation_are_dropped_at_unmap() {
        let (instance, device) = noop_device();
        let mut store = map_async_store(&instance, true);
        let buffer = push_buffer(
            &mut store,
            &device,
            wgpu_types::BufferUsages::COPY_DST,
            true,
        );

        set_range(&mut store, buffer, vec![1, 2, 3, 4], 0);
        assert_eq!(get_range(&mut store, buffer)[..4], [1, 2, 3, 4]);
        unmap(&mut store, buffer);
        let contents = &store
            .data()
            .table
            .get(&Resource::<Buffer>::new_borrow(buffer))
            .unwrap()
            .contents;
        assert!(contents.is_none());
    }

    #[test]
    fn mapped_ranges_that_overlap_must_be_equal() {
        let (instance, device) = noop_device();
        let mut store = map_async_store(&instance, true);
        let buffer = push_buffer(
            &mut store,
            &device,
            wgpu_types::BufferUsages::MAP_READ,
            false,
        );
        map(&mut store, buffer, webgpu::GpuMapMode::READ);
        let mut get = |offset, size| {
            webgpu::HostGpuBuffer::get_mapped_range_get_with_copy(
                &mut store.data_mut().webgpu_ctx(),
                Resource::new_borrow(buffer),
                Some(offset),
                Some(size),
            )
            .unwrap()
            .map_err(|e| e.kind)
        };

        assert!(get(8, 8).is_ok());
        // The same range again.
        assert!(get(8, 8).is_ok());
        // Next to it, and empty at its end.
        assert!(get(0, 8).is_ok());
        assert!(get(16, 0).is_ok());
        // Inside it, and containing it.
        for (offset, size) in [(8, 4), (0, 16)] {
            assert!(matches!(
                get(offset, size),
                Err(webgpu::GetMappedRangeErrorKind::OperationError)
            ));
        }
    }

    #[test]
    fn mapped_ranges_are_deleted_at_unmap_and_drop() {
        let (instance, device) = noop_device();
        let mut store = map_async_store(&instance, true);
        let buffer = push_buffer(
            &mut store,
            &device,
            wgpu_types::BufferUsages::MAP_READ,
            false,
        );
        let table_len = store.data().table.len();

        map(&mut store, buffer, webgpu::GpuMapMode::READ);
        webgpu::HostGpuBuffer::get_mapped_range_get_with_copy(
            &mut store.data_mut().webgpu_ctx(),
            Resource::new_borrow(buffer),
            Some(0),
            Some(8),
        )
        .unwrap()
        .unwrap();
        set_range(&mut store, buffer, vec![1, 2, 3, 4], 8);
        assert_eq!(store.data().table.len(), table_len + 2);
        unmap(&mut store, buffer);
        assert_eq!(store.data().table.len(), table_len);

        map(&mut store, buffer, webgpu::GpuMapMode::READ);
        get_range(&mut store, buffer);
        webgpu::HostGpuBuffer::drop(
            &mut store.data_mut().webgpu_ctx(),
            Resource::new_own(buffer),
        )
        .unwrap();
        assert_eq!(store.data().table.len(), table_len - 1);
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
        let (instance, device) = noop_device();
        let error_handler = &device.error_handler;
        let encoder = device
            .device
            .create_command_encoder(&wgpu_types::CommandEncoderDescriptor::default());
        let command_buffer = encoder.finish(&wgpu_types::CommandBufferDescriptor::default());
        let mut table = wasmtime::component::ResourceTable::new();
        let command_buffer = table
            .push(CommandBuffer {
                command_buffer,
                label: String::new(),
            })
            .unwrap();
        let queue = table
            .push(Queue {
                queue: Arc::clone(&device.queue),
                label: Arc::clone(&device.queue_label),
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

        assert!(validation_error(error_handler, || submit(&mut ctx)).is_none());
        let err = validation_error(error_handler, || submit(&mut ctx));
        assert!(err.is_some(), "the second submit wasn't rejected");
    }

    #[test]
    fn write_buffer_to_an_unaligned_offset_is_a_validation_error() {
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table
            .push(new_buffer(
                &device,
                wgpu_types::BufferUsages::COPY_DST,
                false,
            ))
            .unwrap();
        let error_handler = &device.error_handler;
        let queue_entry = table
            .push(Queue {
                queue: Arc::clone(&device.queue),
                label: Arc::clone(&device.queue_label),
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

        assert!(validation_error(error_handler, || write(4)).is_none());
        assert!(validation_error(error_handler, || write(2)).is_some());
        assert!(validation_error(error_handler, || write(16)).is_some());
    }

    #[test]
    fn write_buffer_data_range_is_checked() {
        let (instance, device) = noop_device();
        let mut table = wasmtime::component::ResourceTable::new();
        let buffer = table
            .push(new_buffer(
                &device,
                wgpu_types::BufferUsages::COPY_DST,
                false,
            ))
            .unwrap();
        let queue = table
            .push(Queue {
                queue: Arc::clone(&device.queue),
                label: Arc::clone(&device.queue_label),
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
    fn bind_group_from_a_texture() {
        let (instance, device) = noop_device();
        let error_handler = Arc::clone(&device.error_handler);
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
            texture_binding_view_dimension: None,
        };
        let mut texture = None;
        let mut layout = None;
        let err = validation_error(&error_handler, || {
            texture = Some(device.device.create_texture(&texture_descriptor));
            layout = Some(device.device.create_bind_group_layout(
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
            ));
            Ok(())
        });
        assert!(err.is_none(), "{err:?}");
        let mut table = wasmtime::component::ResourceTable::new();
        let device = table.push(device).unwrap();
        let texture = table
            .push(Texture {
                texture: texture.unwrap(),
                label: String::new(),
            })
            .unwrap();
        let layout = table
            .push(BindGroupLayout {
                bind_group_layout: layout.unwrap(),
                label: String::new(),
            })
            .unwrap();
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
        assert!(ctx.table.get(&bind_group.unwrap()).is_ok());
    }

    #[test]
    fn compilation_message_positions_are_utf8_bytes() {
        let (_instance, device) = noop_device();
        let source = "// header\n/* \u{e9}\u{1F600} */ fn f() -> u32 { return 1u + 1i; }";
        let err = validation_error(&device.error_handler, || {
            let shader = device.device.create_shader_module(
                &wgpu_core::pipeline::ShaderModuleDescriptor {
                    label: None,
                    runtime_checks: wgpu_types::ShaderRuntimeChecks::default(),
                },
                wgpu_core::pipeline::ShaderModuleSource::Wgsl(Cow::Borrowed(source)),
            );
            let [message] = &shader.compilation_info().messages[..] else {
                panic!("{:?}", shader.compilation_info().messages);
            };
            let message = CompilationMessage::from(message);
            let start = message.offset as usize;
            let end = start + message.length as usize;
            assert_eq!(
                &source[start..end],
                "fn f() -> u32 { return 1u + 1i; }",
                "{message:?}"
            );
            assert_eq!(message.line_num, 2);
            assert_eq!(message.line_pos as usize, start - "// header\n".len() + 1);
            Ok(())
        });
        assert!(err.is_some(), "shader should fail to compile");
    }

    #[test]
    fn bind_group_layout_entry_needs_exactly_one_binding_type() {
        let (instance, device) = noop_device();
        let error_handler = Arc::clone(&device.error_handler);
        let mut table = wasmtime::component::ResourceTable::new();
        let device = table.push(device).unwrap();
        let options = Default::default();
        let mut ctx = WasiWebGpuCtx {
            instance: &instance,
            table: &mut table,
            poll_notifier: &|_: crate::PollDevicesRequest| {},
            options: &options,
        };
        fn buffer() -> webgpu::GpuBufferBindingLayout {
            webgpu::GpuBufferBindingLayout {
                type_: None,
                has_dynamic_offset: None,
                min_binding_size: None,
            }
        }
        fn sampler() -> webgpu::GpuSamplerBindingLayout {
            webgpu::GpuSamplerBindingLayout { type_: None }
        }
        for (buffer, sampler, invalid) in [
            (None, None, true),
            (Some(buffer()), None, false),
            (Some(buffer()), Some(sampler()), true),
        ] {
            let entry = webgpu::GpuBindGroupLayoutEntry {
                binding: 0,
                visibility: webgpu::GpuShaderStage::COMPUTE,
                buffer,
                sampler,
                texture: None,
                storage_texture: None,
            };
            let err = validation_error(&error_handler, || {
                webgpu::HostGpuDevice::create_bind_group_layout(
                    &mut ctx,
                    Resource::new_borrow(device.rep()),
                    webgpu::GpuBindGroupLayoutDescriptor {
                        entries: vec![entry],
                        label: None,
                    },
                )?;
                Ok(())
            });
            assert_eq!(err.is_some(), invalid, "{err:?}");
        }
    }
}
