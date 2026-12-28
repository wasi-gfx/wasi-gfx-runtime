use crate::surface::MainThreadSpawner;
use std::marker::PhantomData;
use std::sync::Arc;
use wasi_gfx::surface::surface_webgpu;
use wasi_webgpu_wasmtime::reexports::wgpu_types;
use wasmtime::{
    bail,
    component::{HasData, Resource},
};

wasmtime::component::bindgen!({
    world: "wasi-gfx:surface/webgpu-imports",
    require_store_data_send: true,
    imports: {
        default: trappable,
    },
    with: {
        "wasi-gfx:surface/surface": crate::surface::wasi_gfx::surface::surface,
        "wasi:webgpu/webgpu": wasi_webgpu_wasmtime::wasi::webgpu::webgpu,
        "wasi-gfx:surface/surface-webgpu.context": Context,
    },
});

// types
pub struct Context {
    pub(crate) surface: wgpu_surface::WgpuSurface,
    pub(crate) configured: bool,
}

// linker connection
pub fn add_to_linker<T>(l: &mut wasmtime::component::Linker<T>) -> wasmtime::Result<()>
where
    T: SurfaceWebgpuCtxView,
{
    wasi_gfx::surface::surface_webgpu::add_to_linker::<_, HasSurfaceWebgpu<T::Spawner>>(
        l,
        T::surface_webgpu_ctx,
    )?;
    Ok(())
}

pub trait SurfaceWebgpuCtxView: Send {
    /// Spawner used to run main-thread-only wgpu calls (e.g. surface creation).
    type Spawner: MainThreadSpawner;
    fn surface_webgpu_ctx(&mut self) -> SurfaceWebgpuCtx<'_, Self::Spawner>;
}

pub struct SurfaceWebgpuCtx<'a, S: MainThreadSpawner> {
    pub table: &'a mut wasmtime::component::ResourceTable,
    pub instance: &'a Arc<wasi_webgpu_wasmtime::reexports::wgpu_core::instance::Instance>,
    pub main_thread_spawner: &'a S,
}

struct HasSurfaceWebgpu<S>(PhantomData<S>);

impl<S: MainThreadSpawner> HasData for HasSurfaceWebgpu<S> {
    type Data<'a> = SurfaceWebgpuCtx<'a, S>;
}

// wasmtime trait impls
impl<'a, S: MainThreadSpawner> surface_webgpu::Host for SurfaceWebgpuCtx<'a, S> {}

impl<'a, S: MainThreadSpawner> surface_webgpu::HostContext for SurfaceWebgpuCtx<'a, S> {
    fn new(
        &mut self,
        surface: Resource<surface_webgpu::Surface>,
    ) -> wasmtime::Result<Resource<surface_webgpu::Context>> {
        let window = self.table.get(&surface)?.arc_clone();
        let instance = Arc::clone(self.instance);

        let surface = futures::executor::block_on(
            self.main_thread_spawner
                .spawn(move || wgpu_surface::WgpuSurface::new(&instance, window)),
        )?;

        Ok(self.table.push(Context {
            surface,
            configured: false,
        })?)
    }

    fn configure(
        &mut self,
        context: Resource<surface_webgpu::Context>,
        configuration: surface_webgpu::ContextConfiguration,
    ) -> wasmtime::Result<()> {
        let device = Arc::clone(self.table.get(&configuration.device)?.device());

        let context = self.table.get_mut(&context)?;

        // https://www.w3.org/TR/webgpu/#abstract-opdef-gputexturedescriptor-for-the-canvas-and-configuration
        let texture_descriptor = wgpu_types::TextureDescriptor {
            // from config/canvas/surface
            size: wgpu_types::Extent3d {
                width: context.surface.window().width(),
                height: context.surface.window().height(),
                depth_or_array_layers: 1,
            },
            format: configuration.format.into(),
            usage: configuration
                .usage
                .map(|usage| usage.try_into().unwrap())
                .unwrap_or(wgpu_types::TextureUsages::RENDER_ATTACHMENT),
            view_formats: configuration
                .view_formats
                .map(|formats| formats.into_iter().map(|f| f.into()).collect::<Vec<_>>())
                .unwrap_or(vec![]),
            // defaults
            label: (),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu_types::TextureDimension::D2,
            texture_binding_view_dimension: None,
        };

        let result = context.surface.configure(
            &device,
            &wgpu_types::SurfaceConfiguration {
                // present in WebGPU, same defaults https://www.w3.org/TR/webgpu/#dictdef-gpucanvasconfiguration
                format: texture_descriptor.format,
                usage: texture_descriptor.usage,
                view_formats: texture_descriptor.view_formats.clone(),
                alpha_mode: configuration
                    .alpha_mode
                    .map(|alpha_mode| alpha_mode.into())
                    .unwrap_or(wgpu_types::CompositeAlphaMode::Opaque),
                color_space: configuration
                    .color_space
                    .map(|color_space| color_space.into())
                    .unwrap_or(wgpu_types::SurfaceColorSpace::Srgb),
                // not present in WebGPU
                width: texture_descriptor.size.width,
                height: texture_descriptor.size.height,
                present_mode: wgpu_types::PresentMode::default(),
                desired_maximum_frame_latency: 2,
            },
        );
        if let Err(err) = result {
            bail!("{err:#?}")
        }

        context.configured = true;
        Ok(())
    }

    fn unconfigure(&mut self, context: Resource<surface_webgpu::Context>) -> wasmtime::Result<()> {
        let context = self.table.get_mut(&context)?;
        context.configured = false;
        Ok(())
    }

    fn get_current_texture(
        &mut self,
        context: Resource<surface_webgpu::Context>,
    ) -> wasmtime::Result<Resource<surface_webgpu::GpuTexture>> {
        let context = self.table.get(&context)?;

        if !context.configured {
            bail!("Not configured")
        }

        let texture = context
            .surface
            .get_current_texture()
            .unwrap()
            .texture
            .unwrap();

        // https://www.w3.org/TR/webgpu/#dom-gpucanvascontext-getcurrenttexture
        // From the spec:
        // > Set this.[[currentTexture]] to the result of calling device.createTexture() with this.[[textureDescriptor]]
        // https://www.w3.org/TR/webgpu/#abstract-opdef-gputexturedescriptor-for-the-canvas-and-configuration
        // > is a GPUTextureDescriptor with the following members: size [...] format [...] usage [...] viewFormats [...] and other members set to their defaults.
        // So the label is the descriptor default: "".
        Ok(self.table.push(wasi_webgpu_wasmtime::Texture {
            label: String::new(),
            texture,
        })?)
    }

    fn present(&mut self, context: Resource<surface_webgpu::Context>) -> wasmtime::Result<()> {
        self.table.get(&context)?.surface.present()?;
        Ok(())
    }

    fn drop(&mut self, surface: Resource<surface_webgpu::Context>) -> wasmtime::Result<()> {
        self.table.delete(surface)?;
        Ok(())
    }
}

mod wgpu_surface {
    //! In its own module so that nothing else in this file can reach the wgpu surface's `Arc` and clone it.

    use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
    use std::sync::Arc;
    use wasi_webgpu_wasmtime::reexports::{wgpu_core, wgpu_types};

    /// A wgpu surface together with the window whose raw handles it was created from.
    pub(crate) struct WgpuSurface {
        // SAFETY: `wgpu_surface` MUST be declared before `window`, so it's dropped first, while the window's handles are still valid. Reordering these fields would cause undefined behavior.
        wgpu_surface: Arc<wgpu_core::instance::Surface>,
        window: crate::Surface,
    }

    impl WgpuSurface {
        /// Creates a wgpu surface for `window`. Must run on the main thread, wgpu documents a panic otherwise on macOS.
        pub(crate) fn new(
            instance: &wgpu_core::instance::Instance,
            window: crate::Surface,
        ) -> Result<Self, wgpu_core::instance::CreateSurfaceError> {
            // SAFETY: `window`'s handles stay valid while it's alive, and it's dropped after the wgpu surface (see the field order of `WgpuSurface`).
            //
            // https://docs.rs/wgpu-core/31.0.1/wgpu_core/instance/struct.Instance.html#method.create_surface
            // From the wgpu-core docs:
            // > `window_handle` must remain valid as long as the returned [`Surface`] is being used.
            //
            // https://docs.rs/raw-window-handle/0.6.2/raw_window_handle/trait.HasWindowHandle.html
            // From the raw-window-handle docs:
            // > This handle should last for the lifetime of the object...
            let wgpu_surface = unsafe {
                instance.create_surface(
                    Some(window.display_handle().unwrap().as_raw()),
                    window.window_handle().unwrap().as_raw(),
                )
            }?;
            Ok(Self {
                wgpu_surface,
                window,
            })
        }

        pub(crate) fn window(&self) -> &crate::Surface {
            &self.window
        }

        pub(crate) fn configure(
            &self,
            device: &Arc<wgpu_core::device::Device>,
            config: &wgpu_types::SurfaceConfiguration<Vec<wgpu_types::TextureFormat>>,
        ) -> Result<(), wgpu_core::present::ConfigureSurfaceError> {
            self.wgpu_surface.configure(device, config)
        }

        pub(crate) fn get_current_texture(
            &self,
        ) -> Result<wgpu_core::present::SurfaceOutput, wgpu_core::present::SurfaceError> {
            self.wgpu_surface.get_current_texture()
        }

        pub(crate) fn present(
            &self,
        ) -> Result<wgpu_types::SurfaceStatus, wgpu_core::present::SurfaceError> {
            self.wgpu_surface.present()
        }
    }
}
