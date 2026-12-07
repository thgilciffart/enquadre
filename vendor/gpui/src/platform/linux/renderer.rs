use super::software::{SoftwareRenderer, Surface};
use crate::{
    DevicePixels, GpuSpecs, PlatformAtlas, Scene, Size,
    platform::blade::{BladeContext, BladeRenderer, BladeSurfaceConfig},
};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use std::{cell::OnceCell, sync::Arc};

#[derive(Default)]
pub(super) struct RendererContext(OnceCell<Option<BladeContext>>);

pub(super) enum Renderer {
    Gpu(Box<BladeRenderer>),
    Cpu(SoftwareRenderer),
}

impl Renderer {
    pub(super) fn new(
        context: &RendererContext,
        window: &(impl HasWindowHandle + HasDisplayHandle),
        size: Size<DevicePixels>,
        transparent: bool,
        software_surface: impl FnOnce() -> anyhow::Result<Surface>,
    ) -> anyhow::Result<Self> {
        let gpu = context.0.get_or_init(|| {
            if std::env::var("ENQUADRE_RENDERER").as_deref() == Ok("cpu") {
                return None;
            }
            match BladeContext::hardware() {
                Ok(context) => Some(context),
                Err(error) => {
                    log::warn!("Vulkan is unavailable: {error:#}");
                    None
                }
            }
        });
        if let Some(gpu) = gpu {
            let config = BladeSurfaceConfig {
                size: blade_graphics::Extent {
                    width: size.width.0.max(1) as u32,
                    height: size.height.0.max(1) as u32,
                    depth: 1,
                },
                transparent,
            };
            match BladeRenderer::new(gpu, window, config) {
                Ok(renderer) => return Ok(Self::Gpu(Box::new(renderer))),
                Err(error) => log::warn!("Unable to create a Vulkan window: {error:#}"),
            }
        }
        Ok(Self::Cpu(SoftwareRenderer::new(
            software_surface()?,
            size,
            transparent,
        )))
    }

    pub(super) fn update_drawable_size(&mut self, size: Size<DevicePixels>) {
        match self {
            Self::Gpu(renderer) => renderer.update_drawable_size(size),
            Self::Cpu(renderer) => renderer.update_drawable_size(size),
        }
    }

    pub(super) fn update_transparency(&mut self, transparent: bool) {
        match self {
            Self::Gpu(renderer) => renderer.update_transparency(transparent),
            Self::Cpu(renderer) => renderer.update_transparency(transparent),
        }
    }

    #[cfg(feature = "x11")]
    pub(super) fn viewport_size(&self) -> Size<DevicePixels> {
        match self {
            Self::Gpu(renderer) => {
                let extent = renderer.viewport_size();
                crate::size(
                    DevicePixels(extent.width as i32),
                    DevicePixels(extent.height as i32),
                )
            }
            Self::Cpu(renderer) => renderer.viewport_size(),
        }
    }

    pub(super) fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        match self {
            Self::Gpu(renderer) => renderer.sprite_atlas().clone(),
            Self::Cpu(renderer) => renderer.sprite_atlas().clone(),
        }
    }

    pub(super) fn gpu_specs(&self) -> GpuSpecs {
        match self {
            Self::Gpu(renderer) => renderer.gpu_specs(),
            Self::Cpu(renderer) => renderer.gpu_specs(),
        }
    }

    pub(super) fn draw(&mut self, scene: &Scene) {
        match self {
            Self::Gpu(renderer) => renderer.draw(scene),
            Self::Cpu(renderer) => renderer.draw(scene),
        }
    }

    pub(super) fn destroy(&mut self) {
        if let Self::Gpu(renderer) = self {
            renderer.destroy();
        }
    }
}
