use std::sync::Arc;

use wasmtime::{bail, component::ResourceTable};

use crate::{types, wasi::webgpu::webgpu};

pub trait ToCore<T> {
    fn to_core(self, table: &ResourceTable) -> T;
}

macro_rules! impl_to_core_for_resource {
    ($($ty:ident { $field:ident: $core:ty }),* $(,)?) => {
        $(
            impl ToCore<Arc<$core>> for wasmtime::component::Resource<types::$ty> {
                fn to_core(self, table: &ResourceTable) -> Arc<$core> {
                    Arc::clone(&table.get(&self).unwrap().$field)
                }
            }
        )*
    };
}

impl_to_core_for_resource!(
    BindGroupLayout {
        bind_group_layout: wgpu_core::binding_model::BindGroupLayout
    },
    PipelineLayout {
        pipeline_layout: wgpu_core::binding_model::PipelineLayout
    },
    Sampler {
        sampler: wgpu_core::resource::Sampler
    },
    ShaderModule {
        shader_module: wgpu_core::pipeline::ShaderModule
    },
    TextureView {
        texture_view: wgpu_core::resource::TextureView
    },
);

impl ToCore<wgpu_types::Extent3d> for webgpu::GpuExtent3D {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::Extent3d {
        // https://www.w3.org/TR/webgpu/#dictdef-gpuextent3ddict
        wgpu_types::Extent3d {
            width: self.width,
            height: self.height.unwrap_or(1),
            depth_or_array_layers: self.depth_or_array_layers.unwrap_or(1),
        }
    }
}

impl ToCore<wgpu_core::binding_model::BufferBinding> for webgpu::GpuBufferBinding {
    fn to_core(self, table: &ResourceTable) -> wgpu_core::binding_model::BufferBinding {
        let buffer = table.get(&self.buffer).unwrap();
        // https://www.w3.org/TR/webgpu/#dictdef-gpubufferbinding
        wgpu_core::binding_model::BufferBinding {
            buffer: Arc::clone(&buffer.buffer),
            offset: self.offset.unwrap_or(0),
            size: self.size,
        }
    }
}

impl<'a> ToCore<wgpu_types::CommandEncoderDescriptor<wgpu_core::Label<'a>>>
    for webgpu::GpuCommandEncoderDescriptor
{
    fn to_core(
        self,
        _table: &ResourceTable,
    ) -> wgpu_types::CommandEncoderDescriptor<wgpu_core::Label<'a>> {
        wgpu_types::CommandEncoderDescriptor {
            label: self.label.map(|l| l.into()),
        }
    }
}

impl<'a> ToCore<wgpu_core::pipeline::ShaderModuleDescriptor<'a>>
    for webgpu::GpuShaderModuleDescriptor
{
    fn to_core(self, _table: &ResourceTable) -> wgpu_core::pipeline::ShaderModuleDescriptor<'a> {
        wgpu_core::pipeline::ShaderModuleDescriptor {
            label: self.label.map(|label| label.into()),
            runtime_checks: wgpu_types::ShaderRuntimeChecks::default(),
        }
    }
}

impl<'a> ToCore<wasmtime::Result<wgpu_core::resource::TextureViewDescriptor<'a>>>
    for webgpu::GpuTextureViewDescriptor
{
    fn to_core(
        self,
        _table: &ResourceTable,
    ) -> wasmtime::Result<wgpu_core::resource::TextureViewDescriptor<'a>> {
        Ok(wgpu_core::resource::TextureViewDescriptor {
            label: self.label.map(|l| l.into()),
            format: self.format.map(|f| f.into()),
            dimension: self.dimension.map(|d| d.into()),
            // https://www.w3.org/TR/webgpu/#texture-view-creation
            range: wgpu_types::ImageSubresourceRange {
                aspect: self
                    .aspect
                    .map(|a| a.into())
                    .unwrap_or(wgpu_types::TextureAspect::All),
                base_mip_level: self.base_mip_level.unwrap_or(0),
                mip_level_count: self.mip_level_count,
                base_array_layer: self.base_array_layer.unwrap_or(0),
                array_layer_count: self.array_layer_count,
            },
            usage: self.usage.map(|usage| usage.try_into().unwrap()),
            // https://www.w3.org/TR/webgpu/#dom-gputextureviewdescriptor-swizzle
            // From the spec:
            // > swizzle, of type DOMString, defaulting to "rgba"
            swizzle: texture_component_swizzle(self.swizzle.as_deref().unwrap_or("rgba"))?,
        })
    }
}

/// Parses `GPUTextureViewDescriptor.swizzle`.
///
/// https://www.w3.org/TR/webgpu/#abstract-opdef-validate-swizzle-string
/// From the spec:
/// > 1. If swizzle does not match the [ECMAScript] regexp `^[rgba01]{4}$`:
/// >     1. Throw a TypeError.
///
/// `create-view` can't return a `TypeError` yet, so an invalid swizzle traps.
/// TODO: return TypeError once able to
fn texture_component_swizzle(
    swizzle: &str,
) -> wasmtime::Result<wgpu_types::TextureComponentSwizzle> {
    fn component(c: char) -> Option<wgpu_types::ComponentSwizzle> {
        match c {
            'r' => Some(wgpu_types::ComponentSwizzle::R),
            'g' => Some(wgpu_types::ComponentSwizzle::G),
            'b' => Some(wgpu_types::ComponentSwizzle::B),
            'a' => Some(wgpu_types::ComponentSwizzle::A),
            '0' => Some(wgpu_types::ComponentSwizzle::Zero),
            '1' => Some(wgpu_types::ComponentSwizzle::One),
            _ => None,
        }
    }
    let components = swizzle.chars().map(component).collect::<Option<Vec<_>>>();
    match components.as_deref() {
        // https://www.w3.org/TR/webgpu/#dom-gputextureviewdescriptor-swizzle
        // From the spec:
        // > When accessed by a shader, the red/green/blue/alpha channels are replaced by the value corresponding to the component specified in swizzle[0], swizzle[1], swizzle[2], and swizzle[3], respectively
        Some(&[r, g, b, a]) => Ok(wgpu_types::TextureComponentSwizzle { r, g, b, a }),
        _ => bail!("TypeError: invalid texture component swizzle {swizzle:?}"),
    }
}

impl<'a> ToCore<wgpu_core::binding_model::PipelineLayoutDescriptor<'a>>
    for webgpu::GpuPipelineLayoutDescriptor
{
    fn to_core(
        self,
        table: &ResourceTable,
    ) -> wgpu_core::binding_model::PipelineLayoutDescriptor<'a> {
        wgpu_core::binding_model::PipelineLayoutDescriptor {
            label: self.label.map(|l| l.into()),
            bind_group_layouts: self
                .bind_group_layouts
                .into_iter()
                .map(|bind_group_layout| {
                    bind_group_layout.map(|bind_group_layout| bind_group_layout.to_core(table))
                })
                .collect::<Vec<_>>()
                .into(),
            // immediate_size is not present in WebGPU
            immediate_size: 0,
        }
    }
}

impl<'a> ToCore<wgpu_core::pipeline::RenderPipelineDescriptor<'a>>
    for webgpu::GpuRenderPipelineDescriptor
{
    fn to_core(self, table: &ResourceTable) -> wgpu_core::pipeline::RenderPipelineDescriptor<'a> {
        wgpu_core::pipeline::RenderPipelineDescriptor {
            label: self.label.map(|l| l.into()),
            layout: match self.layout {
                webgpu::GpuLayoutMode::Specific(layout) => Some(layout.to_core(table)),
                webgpu::GpuLayoutMode::Auto => None,
            },
            vertex: self.vertex.to_core(table),
            primitive: self.primitive.map(|p| p.to_core(table)).unwrap_or_default(),
            depth_stencil: self.depth_stencil.map(|ds| ds.to_core(table)),
            multisample: self
                .multisample
                .map(|ms| ms.to_core(table))
                .unwrap_or_default(),
            fragment: self.fragment.map(|f| f.to_core(table)),
            // multiview_mask and cache are not present in WebGPU
            multiview_mask: None,
            cache: None,
        }
    }
}

impl ToCore<wgpu_types::MultisampleState> for webgpu::GpuMultisampleState {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::MultisampleState {
        // https://www.w3.org/TR/webgpu/#dictdef-gpumultisamplestate
        wgpu_types::MultisampleState {
            count: self.count.unwrap_or(1),
            mask: self.mask.unwrap_or(0xFFFFFFFF).into(),
            alpha_to_coverage_enabled: self.alpha_to_coverage_enabled.unwrap_or(false),
        }
    }
}

impl ToCore<wgpu_types::DepthStencilState> for webgpu::GpuDepthStencilState {
    fn to_core(self, table: &ResourceTable) -> wgpu_types::DepthStencilState {
        // https://www.w3.org/TR/webgpu/#depth-stencil-state
        wgpu_types::DepthStencilState {
            format: self.format.into(),
            depth_write_enabled: self.depth_write_enabled,
            depth_compare: self.depth_compare.map(|dc| dc.into()),
            stencil: wgpu_types::StencilState {
                front: self
                    .stencil_front
                    .map(|f| f.to_core(table))
                    .unwrap_or_default(),
                back: self
                    .stencil_back
                    .map(|b| b.to_core(table))
                    .unwrap_or_default(),
                read_mask: self.stencil_read_mask.unwrap_or(0xFFFFFFFF),
                write_mask: self.stencil_write_mask.unwrap_or(0xFFFFFFFF),
            },
            bias: wgpu_types::DepthBiasState {
                constant: self.depth_bias.unwrap_or(0),
                slope_scale: self.depth_bias_slope_scale.unwrap_or(0.0),
                clamp: self.depth_bias_clamp.unwrap_or(0.0),
            },
        }
    }
}

impl ToCore<wgpu_types::StencilFaceState> for webgpu::GpuStencilFaceState {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::StencilFaceState {
        wgpu_types::StencilFaceState {
            compare: self
                .compare
                .map(|c| c.into())
                .unwrap_or(wgpu_types::CompareFunction::Always),
            fail_op: self
                .fail_op
                .map(|fo| fo.into())
                .unwrap_or(wgpu_types::StencilOperation::Keep),
            depth_fail_op: self
                .depth_fail_op
                .map(|dfo| dfo.into())
                .unwrap_or(wgpu_types::StencilOperation::Keep),
            pass_op: self
                .pass_op
                .map(|po| po.into())
                .unwrap_or(wgpu_types::StencilOperation::Keep),
        }
    }
}

impl ToCore<wgpu_types::PrimitiveState> for webgpu::GpuPrimitiveState {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::PrimitiveState {
        // https://www.w3.org/TR/webgpu/#dictdef-gpuprimitivestate
        wgpu_types::PrimitiveState {
            topology: self
                .topology
                .map(|t| t.into())
                .unwrap_or(wgpu_types::PrimitiveTopology::TriangleList),
            strip_index_format: self.strip_index_format.map(|f| f.into()),
            front_face: self
                .front_face
                .map(|x| x.into())
                .unwrap_or(wgpu_types::FrontFace::Ccw),
            cull_mode: self.cull_mode.and_then(|cm| cm.into()),
            unclipped_depth: self.unclipped_depth.unwrap_or(false),
            // polygon_mode and conservative are not present in WebGPU
            polygon_mode: wgpu_types::PolygonMode::Fill,
            conservative: false,
        }
    }
}

impl<'a> ToCore<wgpu_core::pipeline::FragmentState<'a>> for webgpu::GpuFragmentState {
    fn to_core(self, table: &ResourceTable) -> wgpu_core::pipeline::FragmentState<'a> {
        wgpu_core::pipeline::FragmentState {
            stage: wgpu_core::pipeline::ProgrammableStageDescriptor {
                module: self.module.to_core(table),
                entry_point: self.entry_point.map(|ep| ep.into()),
                constants: self
                    .constants
                    .map(|constants| {
                        // TODO: can we get rid of the clone here?
                        let constants = table.get(&constants).unwrap().clone();
                        constants.into_iter().collect()
                    })
                    .unwrap_or_default(),
                zero_initialize_workgroup_memory: true,
            },
            targets: self
                .targets
                .into_iter()
                .map(|t| t.map(|t| t.to_core(table)))
                .collect::<Vec<_>>()
                .into(),
        }
    }
}

impl ToCore<wgpu_types::ColorTargetState> for webgpu::GpuColorTargetState {
    fn to_core(self, table: &ResourceTable) -> wgpu_types::ColorTargetState {
        // https://www.w3.org/TR/webgpu/#color-target-state
        wgpu_types::ColorTargetState {
            format: self.format.into(),
            blend: self.blend.map(|b| b.to_core(table)),
            write_mask: self
                .write_mask
                .unwrap_or(webgpu::GpuColorWrite::ALL)
                .try_into()
                .unwrap(),
        }
    }
}

impl ToCore<wgpu_types::BlendState> for webgpu::GpuBlendState {
    fn to_core(self, table: &ResourceTable) -> wgpu_types::BlendState {
        wgpu_types::BlendState {
            color: self.color.to_core(table),
            alpha: self.alpha.to_core(table),
        }
    }
}

impl ToCore<wgpu_types::BlendComponent> for webgpu::GpuBlendComponent {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::BlendComponent {
        wgpu_types::BlendComponent {
            // https://www.w3.org/TR/webgpu/#dictdef-gpublendcomponent
            operation: self
                .operation
                .map(|x| x.into())
                .unwrap_or(wgpu_types::BlendOperation::Add),
            src_factor: self
                .src_factor
                .map(|x| x.into())
                .unwrap_or(wgpu_types::BlendFactor::One),
            dst_factor: self
                .dst_factor
                .map(|x| x.into())
                .unwrap_or(wgpu_types::BlendFactor::Zero),
        }
    }
}

impl<'a> ToCore<wgpu_core::pipeline::VertexState<'a>> for webgpu::GpuVertexState {
    fn to_core(self, table: &ResourceTable) -> wgpu_core::pipeline::VertexState<'a> {
        // https://www.w3.org/TR/webgpu/#dictdef-gpuvertexstate
        wgpu_core::pipeline::VertexState {
            stage: wgpu_core::pipeline::ProgrammableStageDescriptor {
                module: self.module.to_core(table),
                entry_point: self.entry_point.map(|e| e.into()),
                constants: self
                    .constants
                    .map(|constants| {
                        // TODO: can we get rid of the clone here?
                        let constants = table.get(&constants).unwrap().clone();
                        constants.into_iter().collect()
                    })
                    .unwrap_or_default(),
                zero_initialize_workgroup_memory: true,
            },
            buffers: self
                .buffers
                .map(|buffer| {
                    buffer
                        .into_iter()
                        .map(|b| b.map(|b| b.to_core(table)))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

impl<'a> ToCore<wgpu_core::pipeline::VertexBufferLayout<'a>> for webgpu::GpuVertexBufferLayout {
    fn to_core(self, table: &ResourceTable) -> wgpu_core::pipeline::VertexBufferLayout<'a> {
        // https://www.w3.org/TR/webgpu/#dictdef-gpuvertexbufferlayout
        wgpu_core::pipeline::VertexBufferLayout {
            array_stride: self.array_stride,
            step_mode: self
                .step_mode
                .map(|sm| sm.into())
                .unwrap_or(wgpu_types::VertexStepMode::Vertex),
            attributes: self
                .attributes
                .into_iter()
                .map(|a| a.to_core(table))
                .collect(),
        }
    }
}

impl ToCore<wgpu_types::VertexAttribute> for webgpu::GpuVertexAttribute {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::VertexAttribute {
        wgpu_types::VertexAttribute {
            format: self.format.into(),
            offset: self.offset,
            shader_location: self.shader_location,
        }
    }
}

impl<'a> ToCore<wgpu_types::TextureDescriptor<wgpu_core::Label<'a>, Vec<wgpu_types::TextureFormat>>>
    for webgpu::GpuTextureDescriptor
{
    fn to_core(
        self,
        table: &ResourceTable,
    ) -> wgpu_types::TextureDescriptor<wgpu_core::Label<'a>, Vec<wgpu_types::TextureFormat>> {
        // https://www.w3.org/TR/webgpu/#gputexturedescriptor
        wgpu_types::TextureDescriptor {
            label: self.label.map(|l| l.into()),
            size: self.size.to_core(table),
            mip_level_count: self.mip_level_count.unwrap_or(1),
            sample_count: self.sample_count.unwrap_or(1),
            dimension: self
                .dimension
                .unwrap_or(webgpu::GpuTextureDimension::D2)
                .into(),
            format: self.format.into(),
            usage: self.usage.try_into().unwrap(),
            view_formats: self
                .view_formats
                .map(|view_formats| {
                    view_formats
                        .into_iter()
                        .map(|view_format| view_format.into())
                        .collect()
                })
                .unwrap_or_default(),
            texture_binding_view_dimension: self.texture_binding_view_dimension.map(|d| d.into()),
        }
    }
}

impl<'a> ToCore<wgpu_core::resource::SamplerDescriptor<'a>> for webgpu::GpuSamplerDescriptor {
    fn to_core(self, _table: &ResourceTable) -> wgpu_core::resource::SamplerDescriptor<'a> {
        // https://www.w3.org/TR/webgpu/#GPUSamplerDescriptor
        wgpu_core::resource::SamplerDescriptor {
            label: self.label.map(|l| l.into()),
            address_modes: [
                self.address_mode_u
                    .map(|am| am.into())
                    .unwrap_or(wgpu_types::AddressMode::ClampToEdge),
                self.address_mode_v
                    .map(|am| am.into())
                    .unwrap_or(wgpu_types::AddressMode::ClampToEdge),
                self.address_mode_w
                    .map(|am| am.into())
                    .unwrap_or(wgpu_types::AddressMode::ClampToEdge),
            ],
            mag_filter: self
                .mag_filter
                .map(|mf| mf.into())
                .unwrap_or(wgpu_types::FilterMode::Nearest),
            min_filter: self
                .min_filter
                .map(|mf| mf.into())
                .unwrap_or(wgpu_types::FilterMode::Nearest),
            mipmap_filter: self
                .mipmap_filter
                .map(|mf| mf.into())
                .unwrap_or(wgpu_types::MipmapFilterMode::Nearest),
            lod_min_clamp: self.lod_min_clamp.unwrap_or(0.0),
            lod_max_clamp: self.lod_max_clamp.unwrap_or(32.0),
            compare: self.compare.map(|compare| compare.into()),
            // TODO: make sure that anisotropy_clamp actually corresponds to maxAnisotropy
            anisotropy_clamp: self.max_anisotropy.unwrap_or(1),
            // border_color is not present in WebGPU
            border_color: None,
        }
    }
}

impl<'a> ToCore<wgpu_types::CommandBufferDescriptor<wgpu_core::Label<'a>>>
    for webgpu::GpuCommandBufferDescriptor
{
    fn to_core(
        self,
        _table: &ResourceTable,
    ) -> wgpu_types::CommandBufferDescriptor<wgpu_core::Label<'a>> {
        wgpu_types::CommandBufferDescriptor {
            label: self.label.map(|l| l.into()),
        }
    }
}

type BindGroupLayoutDescriptor<'a> =
    wgpu_core::binding_model::BindGroupLayoutDescriptor<'a, wgpu_types::BindGroupLayoutEntry>;

impl<'a> ToCore<wasmtime::Result<BindGroupLayoutDescriptor<'a>>>
    for webgpu::GpuBindGroupLayoutDescriptor
{
    fn to_core(self, table: &ResourceTable) -> wasmtime::Result<BindGroupLayoutDescriptor<'a>> {
        Ok(wgpu_core::binding_model::BindGroupLayoutDescriptor {
            label: self.label.map(|l| l.into()),
            entries: self
                .entries
                .into_iter()
                .map(|entry| entry.to_core(table))
                .collect::<wasmtime::Result<Vec<_>>>()?
                .into(),
        })
    }
}

impl ToCore<wasmtime::Result<wgpu_types::BindGroupLayoutEntry>>
    for webgpu::GpuBindGroupLayoutEntry
{
    fn to_core(self, table: &ResourceTable) -> wasmtime::Result<wgpu_types::BindGroupLayoutEntry> {
        Ok(wgpu_types::BindGroupLayoutEntry {
            binding: self.binding,
            visibility: self.visibility.try_into().unwrap(),
            ty: match (
                self.buffer,
                self.sampler,
                self.texture,
                self.storage_texture,
            ) {
                (Some(buffer), None, None, None) => buffer.to_core(table),
                (None, Some(sampler), None, None) => sampler.to_core(table),
                (None, None, Some(texture), None) => texture.to_core(table),
                (None, None, None, Some(storage_texture)) => storage_texture.to_core(table),
                (None, None, None, None) => bail!("TODO: gpu-bind-group-layout-entry with none of buffer, sampler, texture, storage-texture set"),
                _ => bail!("TODO: gpu-bind-group-layout-entry with more than one of buffer, sampler, texture, storage-texture set"),
            },
            // count is not present in WebGPU
            count: None,
        })
    }
}

impl ToCore<wgpu_types::BindingType> for webgpu::GpuBufferBindingLayout {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::BindingType {
        // https://www.w3.org/TR/webgpu/#dictdef-gpubufferbindinglayout
        wgpu_types::BindingType::Buffer {
            ty: self
                .type_
                .map(|t| t.into())
                .unwrap_or(wgpu_types::BufferBindingType::Uniform),
            has_dynamic_offset: self.has_dynamic_offset.unwrap_or(false),
            min_binding_size: self.min_binding_size.map(|x| x.try_into().unwrap()),
        }
    }
}

impl ToCore<wgpu_types::BindingType> for webgpu::GpuSamplerBindingLayout {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::BindingType {
        // https://www.w3.org/TR/webgpu/#dictdef-gpusamplerbindinglayout
        wgpu_types::BindingType::Sampler(
            self.type_
                .map(|t| t.into())
                .unwrap_or(wgpu_types::SamplerBindingType::Filtering),
        )
    }
}

impl ToCore<wgpu_types::BindingType> for webgpu::GpuTextureBindingLayout {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::BindingType {
        // https://www.w3.org/TR/webgpu/#enumdef-gputexturesampletype
        wgpu_types::BindingType::Texture {
            sample_type: self
                .sample_type
                .map(|st| st.into())
                .unwrap_or(wgpu_types::TextureSampleType::Float { filterable: true }),
            view_dimension: self
                .view_dimension
                .unwrap_or(webgpu::GpuTextureViewDimension::D2)
                .into(),
            multisampled: self.multisampled.unwrap_or(false),
        }
    }
}

impl ToCore<wgpu_types::BindingType> for webgpu::GpuStorageTextureBindingLayout {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::BindingType {
        // https://www.w3.org/TR/webgpu/#dictdef-gpustoragetexturebindinglayout
        wgpu_types::BindingType::StorageTexture {
            access: self
                .access
                .map(|access| access.into())
                .unwrap_or(wgpu_types::StorageTextureAccess::WriteOnly),
            format: self.format.into(),
            view_dimension: self
                .view_dimension
                .map(|view_dimension| view_dimension.into())
                .unwrap_or(wgpu_types::TextureViewDimension::D2),
        }
    }
}

// see begin_render_pass
// impl<'a> ToCore<wgpu_core::command::RenderPassDescriptor<'a>> for webgpu::GpuRenderPassDescriptor {
//     fn to_core(self, table: &ResourceTable) -> wgpu_core::command::RenderPassDescriptor<'a> {
//         wgpu_core::command::RenderPassDescriptor {
//             label: self.label.map(|l| l.into()),
//             color_attachments: self
//                 .color_attachments
//                 .into_iter()
//                 .map(|c| Some(c.to_core(table)))
//                 .collect::<Vec<_>>()
//                 .into(),
//             // depth_stencil_attachment: self.depth_stencil_attachment.map(|d| d.to_core(table)),
//             // timestamp_writes: self.timestamp_writes,
//             // occlusion_query_set: self.occlusion_query_set,
//             // TODO: self.max_draw_count not used
//         }
//     }
// }

type RenderPassDepthStencilAttachment =
    wgpu_core::command::RenderPassDepthStencilAttachment<Arc<wgpu_core::resource::TextureView>>;

impl ToCore<RenderPassDepthStencilAttachment> for webgpu::GpuRenderPassDepthStencilAttachment {
    fn to_core(self, table: &ResourceTable) -> RenderPassDepthStencilAttachment {
        fn pass_channel_from_options<V>(
            load_op: Option<webgpu::GpuLoadOp>,
            store_op: Option<webgpu::GpuStoreOp>,
            clear_value: Option<V>,
            read_only: Option<bool>,
        ) -> wgpu_core::command::PassChannel<Option<V>> {
            let load_op = load_op.map(|load_op| match load_op {
                webgpu::GpuLoadOp::Load => wgpu_core::command::LoadOp::Load,
                webgpu::GpuLoadOp::Clear => wgpu_core::command::LoadOp::Clear(clear_value),
            });

            wgpu_core::command::PassChannel {
                load_op,
                store_op: store_op.map(|x| x.into()),
                // https://www.w3.org/TR/webgpu/#dictdef-gpurenderpassdepthstencilattachment
                read_only: read_only.unwrap_or(false), //: read_only.unwrap_or(false),
            }
        }

        // https://www.w3.org/TR/webgpu/#dictdef-gpurenderpassdepthstencilattachment
        wgpu_core::command::RenderPassDepthStencilAttachment {
            view: self.view.to_core(table),
            depth: pass_channel_from_options::<f32>(
                self.depth_load_op,
                self.depth_store_op,
                self.depth_clear_value,
                self.depth_read_only,
            ),
            stencil: pass_channel_from_options::<u32>(
                self.stencil_load_op,
                self.stencil_store_op,
                self.stencil_clear_value,
                self.stencil_read_only,
            ),
        }
    }
}

impl ToCore<wgpu_core::command::RenderPassColorAttachment>
    for webgpu::GpuRenderPassColorAttachment
{
    fn to_core(self, table: &ResourceTable) -> wgpu_core::command::RenderPassColorAttachment {
        // https://gpuweb.github.io/gpuweb/#dom-gpurenderpasscolorattachment-clearvalue
        let clear_value = self.clear_value.unwrap_or(webgpu::GpuColor {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        });

        let load_op = match self.load_op {
            webgpu::GpuLoadOp::Load => wgpu_core::command::LoadOp::Load,
            webgpu::GpuLoadOp::Clear => wgpu_core::command::LoadOp::Clear(clear_value.into()),
        };

        wgpu_core::command::RenderPassColorAttachment {
            view: self.view.to_core(table),
            resolve_target: self
                .resolve_target
                .map(|resolve_target| resolve_target.to_core(table)),
            load_op,
            store_op: self.store_op.into(),
            depth_slice: self.depth_slice,
        }
    }
}

impl<'a> ToCore<wgpu_types::BufferDescriptor<wgpu_core::Label<'a>>>
    for webgpu::GpuBufferDescriptor
{
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::BufferDescriptor<wgpu_core::Label<'a>> {
        // https://www.w3.org/TR/webgpu/#gpubufferdescriptor
        wgpu_types::BufferDescriptor {
            label: self.label.map(|l| l.into()),
            size: self.size,
            usage: self.usage.try_into().unwrap(),
            mapped_at_creation: self.mapped_at_creation.unwrap_or(false),
        }
    }
}

impl ToCore<Result<wgpu_types::Features, webgpu::RequestDeviceError>>
    for Vec<webgpu::GpuFeatureName>
{
    fn to_core(
        self,
        _table: &ResourceTable,
    ) -> Result<wgpu_types::Features, webgpu::RequestDeviceError> {
        // From the spec:
        // > 1. If any of the following requirements are unmet:
        // >  - The set of values in descriptor.requiredFeatures must be a subset of those in adapter.[[features]].
        // > Then issue the following steps on contentTimeline and return:
        // >  1. Reject promise with a TypeError.
        // https://www.w3.org/TR/webgpu/#dom-gpuadapter-requestdevice
        let unsupported = |feature: &str| webgpu::RequestDeviceError {
            kind: webgpu::RequestDeviceErrorKind::TypeError,
            message: format!("{feature} is not supported"),
        };
        let features_webgpu = self
            .into_iter()
            .map(|feature| {
                Ok(match feature {
                    webgpu::GpuFeatureName::CoreFeaturesAndLimits => {
                        wgpu_types::FeaturesWebGPU::CORE_FEATURES_AND_LIMITS
                    }
                    webgpu::GpuFeatureName::DepthClipControl => {
                        wgpu_types::FeaturesWebGPU::DEPTH_CLIP_CONTROL
                    }
                    webgpu::GpuFeatureName::Depth32floatStencil8 => {
                        wgpu_types::FeaturesWebGPU::DEPTH32FLOAT_STENCIL8
                    }
                    webgpu::GpuFeatureName::TextureCompressionBc => {
                        wgpu_types::FeaturesWebGPU::TEXTURE_COMPRESSION_BC
                    }
                    webgpu::GpuFeatureName::TextureCompressionBcSliced3d => {
                        wgpu_types::FeaturesWebGPU::TEXTURE_COMPRESSION_BC_SLICED_3D
                    }
                    webgpu::GpuFeatureName::TextureCompressionEtc2 => {
                        wgpu_types::FeaturesWebGPU::TEXTURE_COMPRESSION_ETC2
                    }
                    webgpu::GpuFeatureName::TextureCompressionAstc => {
                        wgpu_types::FeaturesWebGPU::TEXTURE_COMPRESSION_ASTC
                    }
                    webgpu::GpuFeatureName::TextureCompressionAstcSliced3d => {
                        wgpu_types::FeaturesWebGPU::TEXTURE_COMPRESSION_ASTC_SLICED_3D
                    }
                    webgpu::GpuFeatureName::TimestampQuery => {
                        wgpu_types::FeaturesWebGPU::TIMESTAMP_QUERY
                    }
                    webgpu::GpuFeatureName::IndirectFirstInstance => {
                        wgpu_types::FeaturesWebGPU::INDIRECT_FIRST_INSTANCE
                    }
                    webgpu::GpuFeatureName::ShaderF16 => wgpu_types::FeaturesWebGPU::SHADER_F16,
                    webgpu::GpuFeatureName::Rg11b10ufloatRenderable => {
                        wgpu_types::FeaturesWebGPU::RG11B10UFLOAT_RENDERABLE
                    }
                    webgpu::GpuFeatureName::Bgra8unormStorage => {
                        wgpu_types::FeaturesWebGPU::BGRA8UNORM_STORAGE
                    }
                    webgpu::GpuFeatureName::Float32Filterable => {
                        wgpu_types::FeaturesWebGPU::FLOAT32_FILTERABLE
                    }
                    webgpu::GpuFeatureName::Float32Blendable => {
                        wgpu_types::FeaturesWebGPU::FLOAT32_BLENDABLE
                    }
                    webgpu::GpuFeatureName::ClipDistances => {
                        wgpu_types::FeaturesWebGPU::CLIP_DISTANCES
                    }
                    webgpu::GpuFeatureName::DualSourceBlending => {
                        wgpu_types::FeaturesWebGPU::DUAL_SOURCE_BLENDING
                    }
                    webgpu::GpuFeatureName::Subgroups => {
                        // TODO: enable once wgpu does
                        // wgpu_types::FeaturesWebGPU::SUBGROUPS
                        return Err(unsupported("subgroups"));
                    }
                    webgpu::GpuFeatureName::TextureFormatsTier1 => {
                        // TODO: enable once wgpu does
                        // wgpu_types::FeaturesWebGPU::TEXTURE_FORMATS_TIER_1
                        return Err(unsupported("texture-formats-tier1"));
                    }
                    webgpu::GpuFeatureName::TextureFormatsTier2 => {
                        // TODO: enable once wgpu does
                        // wgpu_types::FeaturesWebGPU::TEXTURE_FORMATS_TIER_2
                        return Err(unsupported("texture-formats-tier2"));
                    }
                    webgpu::GpuFeatureName::PrimitiveIndex => {
                        wgpu_types::FeaturesWebGPU::PRIMITIVE_INDEX
                    }
                    webgpu::GpuFeatureName::TextureComponentSwizzle => {
                        wgpu_types::FeaturesWebGPU::TEXTURE_COMPONENT_SWIZZLE
                    }
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(wgpu_types::Features {
            features_webgpu,
            // Don't enable any native features
            features_wgpu: wgpu_types::FeaturesWGPU::empty(),
        })
    }
}

impl ToCore<Result<wgpu_types::Limits, webgpu::RequestDeviceError>>
    for &webgpu::RecordOptionGpuSize64
{
    fn to_core(
        self,
        _table: &ResourceTable,
    ) -> Result<wgpu_types::Limits, webgpu::RequestDeviceError> {
        // this is a temporary solution while limit keys are strings
        fn limits_record_to_core_limits(
            record: &webgpu::RecordOptionGpuSize64,
        ) -> Result<wgpu_types::Limits, webgpu::RequestDeviceError> {
            let mut limits = wgpu_types::Limits::defaults();

            for (key, value) in record {
                // make sure keys are not case sensitive and support kebab-case
                let key = key.to_owned().replace("-", "").to_lowercase();
                match key.as_str() {
                    "maxtexturedimension1d" => {
                        if let Some(value) = value {
                            limits.max_texture_dimension_1d = *value as u32;
                        }
                    }
                    "maxtexturedimension2d" => {
                        if let Some(value) = value {
                            limits.max_texture_dimension_2d = *value as u32;
                        }
                    }
                    "maxtexturedimension3d" => {
                        if let Some(value) = value {
                            limits.max_texture_dimension_3d = *value as u32;
                        }
                    }
                    "maxtexturearraylayers" => {
                        if let Some(value) = value {
                            limits.max_texture_array_layers = *value as u32;
                        }
                    }
                    "maxbindgroups" => {
                        if let Some(value) = value {
                            limits.max_bind_groups = *value as u32;
                        }
                    }
                    "maxbindgroupsplusvertexbuffers" => {
                        if let Some(value) = value {
                            limits.max_bind_groups_plus_vertex_buffers = *value as u32;
                        }
                    }
                    "maximmediatesize" => {
                        if let Some(value) = value {
                            limits.max_immediate_size = *value as u32;
                        }
                    }
                    "maxbindingsperbindgroup" => {
                        if let Some(value) = value {
                            limits.max_bindings_per_bind_group = *value as u32;
                        }
                    }
                    "maxdynamicuniformbuffersperpipelinelayout" => {
                        if let Some(value) = value {
                            limits.max_dynamic_uniform_buffers_per_pipeline_layout = *value as u32;
                        }
                    }
                    "maxdynamicstoragebuffersperpipelinelayout" => {
                        if let Some(value) = value {
                            limits.max_dynamic_storage_buffers_per_pipeline_layout = *value as u32;
                        }
                    }
                    "maxsampledtexturespershaderstage" => {
                        if let Some(value) = value {
                            limits.max_sampled_textures_per_shader_stage = *value as u32;
                        }
                    }
                    "maxsamplerspershaderstage" => {
                        if let Some(value) = value {
                            limits.max_samplers_per_shader_stage = *value as u32;
                        }
                    }
                    "maxstoragebufferspershaderstage" => {
                        if let Some(value) = value {
                            limits.max_storage_buffers_per_shader_stage = *value as u32;
                        }
                    }
                    "maxstoragebuffersinvertexstage" => {
                        if let Some(value) = value {
                            limits.max_storage_buffers_in_vertex_stage = *value as u32;
                        }
                    }
                    "maxstoragebuffersinfragmentstage" => {
                        if let Some(value) = value {
                            limits.max_storage_buffers_in_fragment_stage = *value as u32;
                        }
                    }
                    "maxstoragetexturespershaderstage" => {
                        if let Some(value) = value {
                            limits.max_storage_textures_per_shader_stage = *value as u32;
                        }
                    }
                    "maxstoragetexturesinvertexstage" => {
                        if let Some(value) = value {
                            limits.max_storage_textures_in_vertex_stage = *value as u32;
                        }
                    }
                    "maxstoragetexturesinfragmentstage" => {
                        if let Some(value) = value {
                            limits.max_storage_textures_in_fragment_stage = *value as u32;
                        }
                    }
                    "maxuniformbufferspershaderstage" => {
                        if let Some(value) = value {
                            limits.max_uniform_buffers_per_shader_stage = *value as u32;
                        }
                    }
                    "maxuniformbufferbindingsize" => {
                        if let Some(value) = value {
                            limits.max_uniform_buffer_binding_size = *value;
                        }
                    }
                    "maxstoragebufferbindingsize" => {
                        if let Some(value) = value {
                            limits.max_storage_buffer_binding_size = *value;
                        }
                    }
                    "minuniformbufferoffsetalignment" => {
                        if let Some(value) = value {
                            limits.min_uniform_buffer_offset_alignment = *value as u32;
                        }
                    }
                    "minstoragebufferoffsetalignment" => {
                        if let Some(value) = value {
                            limits.min_storage_buffer_offset_alignment = *value as u32;
                        }
                    }
                    "maxvertexbuffers" => {
                        if let Some(value) = value {
                            limits.max_vertex_buffers = *value as u32;
                        }
                    }
                    "maxbuffersize" => {
                        if let Some(value) = value {
                            limits.max_buffer_size = *value;
                        }
                    }
                    "maxvertexattributes" => {
                        if let Some(value) = value {
                            limits.max_vertex_attributes = *value as u32;
                        }
                    }
                    "maxvertexbufferarraystride" => {
                        if let Some(value) = value {
                            limits.max_vertex_buffer_array_stride = *value as u32;
                        }
                    }
                    "maxinterstageshadervariables" => {
                        if let Some(value) = value {
                            limits.max_inter_stage_shader_variables = *value as u32;
                        }
                    }
                    "maxcolorattachments" => {
                        if let Some(value) = value {
                            limits.max_color_attachments = *value as u32;
                        }
                    }
                    "maxcolorattachmentbytespersample" => {
                        if let Some(value) = value {
                            limits.max_color_attachment_bytes_per_sample = *value as u32;
                        }
                    }
                    "maxcomputeworkgroupstoragesize" => {
                        if let Some(value) = value {
                            limits.max_compute_workgroup_storage_size = *value as u32;
                        }
                    }
                    "maxcomputeinvocationsperworkgroup" => {
                        if let Some(value) = value {
                            limits.max_compute_invocations_per_workgroup = *value as u32;
                        }
                    }
                    "maxcomputeworkgroupsizex" => {
                        if let Some(value) = value {
                            limits.max_compute_workgroup_size_x = *value as u32;
                        }
                    }
                    "maxcomputeworkgroupsizey" => {
                        if let Some(value) = value {
                            limits.max_compute_workgroup_size_y = *value as u32;
                        }
                    }
                    "maxcomputeworkgroupsizez" => {
                        if let Some(value) = value {
                            limits.max_compute_workgroup_size_z = *value as u32;
                        }
                    }
                    "maxcomputeworkgroupsperdimension" => {
                        if let Some(value) = value {
                            limits.max_compute_workgroups_per_dimension = *value as u32;
                        }
                    }
                    // From the spec:
                    // > 2. All of the requirements in the following steps must be met.
                    // >  2. For each [key, value] in descriptor.requiredLimits for which value is not undefined:
                    // >   1. key must be the name of a member of supported limits.
                    // > 3. If any are unmet, issue the following steps on contentTimeline and return:
                    // >  1. Reject promise with an OperationError.
                    // https://www.w3.org/TR/webgpu/#dom-gpuadapter-requestdevice
                    key if value.is_some() => {
                        return Err(webgpu::RequestDeviceError {
                            kind: webgpu::RequestDeviceErrorKind::OperationError,
                            message: format!("{key} is not a known limit"),
                        })
                    }
                    _ => {}
                }
            }

            // From the spec:
            // > Let limits be a new supported limits object with the default limits as defined by the adapter.[[default feature level]].
            // > For each (key, value) pair in descriptor.requiredLimits:
            // >  1. If value is not undefined and value is better than limits[key]:
            // >    1. Set limits[key] to value.
            // https://www.w3.org/TR/webgpu/#a-new-device
            Ok(limits.or_better_values_from(&wgpu_types::Limits::defaults()))
        }

        limits_record_to_core_limits(self)
    }
}

impl ToCore<wgpu_types::TexelCopyTextureInfo<Arc<wgpu_core::resource::Texture>>>
    for webgpu::GpuTexelCopyTextureInfo
{
    fn to_core(
        self,
        table: &ResourceTable,
    ) -> wgpu_types::TexelCopyTextureInfo<Arc<wgpu_core::resource::Texture>> {
        let texture = table.get(&self.texture).unwrap();
        // https://www.w3.org/TR/webgpu/#gputexelcopytextureinfo
        wgpu_types::TexelCopyTextureInfo {
            texture: Arc::clone(&texture.texture),
            mip_level: self.mip_level.unwrap_or(0),
            origin: self.origin.map(|o| o.to_core(table)).unwrap_or_default(),
            aspect: self
                .aspect
                .map(|a| a.into())
                .unwrap_or(wgpu_types::TextureAspect::All),
        }
    }
}

impl ToCore<wgpu_types::Origin3d> for webgpu::GpuOrigin3D {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::Origin3d {
        // https://www.w3.org/TR/webgpu/#dictdef-gpuorigin3ddict
        wgpu_types::Origin3d {
            x: self.x.unwrap_or(0),
            y: self.y.unwrap_or(0),
            z: self.z.unwrap_or(0),
        }
    }
}

impl ToCore<wgpu_types::TexelCopyBufferLayout> for webgpu::GpuTexelCopyBufferLayout {
    fn to_core(self, _table: &ResourceTable) -> wgpu_types::TexelCopyBufferLayout {
        // https://www.w3.org/TR/webgpu/#gputexelcopybufferlayout
        wgpu_types::TexelCopyBufferLayout {
            offset: self.offset.unwrap_or(0),
            bytes_per_row: self.bytes_per_row,
            rows_per_image: self.rows_per_image,
        }
    }
}

impl<'a> ToCore<wgpu_core::pipeline::ComputePipelineDescriptor<'a>>
    for webgpu::GpuComputePipelineDescriptor
{
    fn to_core(self, table: &ResourceTable) -> wgpu_core::pipeline::ComputePipelineDescriptor<'a> {
        wgpu_core::pipeline::ComputePipelineDescriptor {
            label: self.label.map(|l| l.into()),
            layout: match self.layout {
                webgpu::GpuLayoutMode::Specific(layout) => Some(layout.to_core(table)),
                webgpu::GpuLayoutMode::Auto => None,
            },
            stage: self.compute.to_core(table),
            cache: None,
        }
    }
}

impl<'a> ToCore<wgpu_core::pipeline::ProgrammableStageDescriptor<'a>>
    for webgpu::GpuProgrammableStage
{
    fn to_core(
        self,
        table: &ResourceTable,
    ) -> wgpu_core::pipeline::ProgrammableStageDescriptor<'a> {
        wgpu_core::pipeline::ProgrammableStageDescriptor {
            module: self.module.to_core(table),
            entry_point: self.entry_point.map(|ep| ep.into()),
            constants: self
                .constants
                .map(|constants| {
                    // TODO: can we get rid of the clone here?
                    let constants = table.get(&constants).unwrap().clone();
                    constants.into_iter().collect()
                })
                .unwrap_or_default(),
            zero_initialize_workgroup_memory: true,
        }
    }
}

impl ToCore<wgpu_core::command::PassTimestampWrites> for webgpu::GpuComputePassTimestampWrites {
    fn to_core(self, table: &ResourceTable) -> wgpu_core::command::PassTimestampWrites {
        wgpu_core::command::PassTimestampWrites {
            query_set: Arc::clone(&table.get(&self.query_set).unwrap().query_set),
            beginning_of_pass_write_index: self.beginning_of_pass_write_index,
            end_of_pass_write_index: self.end_of_pass_write_index,
        }
    }
}

impl ToCore<wgpu_core::command::PassTimestampWrites> for webgpu::GpuRenderPassTimestampWrites {
    fn to_core(self, table: &ResourceTable) -> wgpu_core::command::PassTimestampWrites {
        wgpu_core::command::PassTimestampWrites {
            query_set: Arc::clone(&table.get(&self.query_set).unwrap().query_set),
            beginning_of_pass_write_index: self.beginning_of_pass_write_index,
            end_of_pass_write_index: self.end_of_pass_write_index,
        }
    }
}

impl ToCore<wgpu_types::TexelCopyBufferInfo<Arc<wgpu_core::resource::Buffer>>>
    for webgpu::GpuTexelCopyBufferInfo
{
    fn to_core(
        self,
        table: &ResourceTable,
    ) -> wgpu_types::TexelCopyBufferInfo<Arc<wgpu_core::resource::Buffer>> {
        // https://www.w3.org/TR/webgpu/#gputexelcopybufferlayout
        wgpu_types::TexelCopyBufferInfo {
            buffer: Arc::clone(&table.get(&self.buffer).unwrap().buffer),
            layout: wgpu_types::TexelCopyBufferLayout {
                offset: self.offset.unwrap_or(0),
                bytes_per_row: self.bytes_per_row,
                rows_per_image: self.rows_per_image,
            },
        }
    }
}

impl<'a> ToCore<wgpu_core::command::RenderBundleEncoderDescriptor<'a>>
    for webgpu::GpuRenderBundleEncoderDescriptor
{
    fn to_core(
        self,
        _table: &ResourceTable,
    ) -> wgpu_core::command::RenderBundleEncoderDescriptor<'a> {
        wgpu_core::command::RenderBundleEncoderDescriptor {
            label: self.label.map(|l| l.into()),
            color_formats: self
                .color_formats
                .iter()
                .map(|f| f.map(|f| f.into()))
                .collect::<Vec<_>>()
                .into(),
            depth_stencil: self.depth_stencil_format.map(|f| {
                wgpu_types::RenderBundleDepthStencil {
                    format: f.into(),
                    depth_read_only: self.depth_read_only.unwrap_or(false),
                    stencil_read_only: self.stencil_read_only.unwrap_or(false),
                }
            }),
            sample_count: self.sample_count.unwrap_or(1),
            multiview: None,
        }
    }
}

impl<'a> ToCore<wgpu_types::QuerySetDescriptor<wgpu_core::Label<'a>>>
    for webgpu::GpuQuerySetDescriptor
{
    fn to_core(
        self,
        _table: &ResourceTable,
    ) -> wgpu_types::QuerySetDescriptor<wgpu_core::Label<'a>> {
        wgpu_types::QuerySetDescriptor::<wgpu_core::Label<'a>> {
            label: self.label.map(|l| l.into()),
            ty: match self.type_ {
                webgpu::GpuQueryType::Occlusion => wgpu_types::QueryType::Occlusion,
                webgpu::GpuQueryType::Timestamp => wgpu_types::QueryType::Timestamp,
                // TODO: Why is PipelineStatistics missing?
            },
            count: self.count,
        }
    }
}

impl<'a> ToCore<wgpu_core::command::RenderBundleDescriptor<'a>>
    for webgpu::GpuRenderBundleDescriptor
{
    fn to_core(self, _table: &ResourceTable) -> wgpu_core::command::RenderBundleDescriptor<'a> {
        wgpu_core::command::RenderBundleDescriptor {
            label: self.label.map(|l| l.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_component_swizzle_parses_valid_swizzles() {
        use wgpu_types::ComponentSwizzle::{self, One, Zero, A, B, G, R};
        fn swizzle(
            r: ComponentSwizzle,
            g: ComponentSwizzle,
            b: ComponentSwizzle,
            a: ComponentSwizzle,
        ) -> wgpu_types::TextureComponentSwizzle {
            wgpu_types::TextureComponentSwizzle { r, g, b, a }
        }
        assert_eq!(
            texture_component_swizzle("rgba").unwrap(),
            wgpu_types::TextureComponentSwizzle::default()
        );
        assert_eq!(
            texture_component_swizzle("abgr").unwrap(),
            swizzle(A, B, G, R)
        );
        assert_eq!(
            texture_component_swizzle("01rr").unwrap(),
            swizzle(Zero, One, R, R)
        );
        assert_eq!(
            texture_component_swizzle("1111").unwrap(),
            swizzle(One, One, One, One)
        );
    }

    #[test]
    fn texture_component_swizzle_rejects_invalid_swizzles() {
        // From the CTS: api/validation/capability_checks/features/texture_component_swizzle.spec.ts
        for swizzle in [
            "",
            "rgbA",
            "RGBA",
            "rgb",
            "rgba01",
            "ɲgba",
            "ɲɧɢɡ",
            "𝐫𝐠𝐛𝐚",
            "ｒｇｂａ",
            "ʳᵍᵇᵃ",
            "000",
            "00000",
            "1234",
            "true",
            "null",
        ] {
            assert!(
                texture_component_swizzle(swizzle).is_err(),
                "{swizzle:?} should be rejected"
            );
        }
    }
}
