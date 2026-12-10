// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Presenting windows from the CPU through `softbuffer`, for hosts without a hardware GPU.
//!
//! When every wgpu adapter is a CPU implementation such as llvmpipe or WARP, presenting through
//! wgpu only adds an emulated GPU copy, and some hosts have no wgpu adapter at all. Then each
//! window keeps a [`Framebuffer`] that an [`ImageRenderer`] re-rasterises where Masonry reports
//! damage, and `softbuffer` presents it.

mod framebuffer;

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::Arc;

use imaging::record::Scene;
use imaging::render::ImageRenderer;
use masonry_core::app::Damage;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::{Window as WindowHandle, WindowId as HandleId};

use self::framebuffer::{Framebuffer, PixelRect};

/// Environment variable that overrides the choice: `softbuffer` or `wgpu`.
const OVERRIDE: &str = "MASONRY_PRESENTER";

/// Why windows are presented through `softbuffer`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Reason {
    /// `MASONRY_PRESENTER=softbuffer`.
    Override,
    /// Every wgpu adapter is a CPU implementation.
    SoftwareAdapters,
    /// wgpu has no adapter, or none that can present to the window.
    WgpuUnavailable,
}

/// Whether windows should be presented through `softbuffer` rather than wgpu, and why.
///
/// `None` when `MASONRY_PRESENTER=wgpu`, or when some adapter is not a CPU implementation.
pub(crate) fn prefer_software(instance: &wgpu::Instance) -> Option<Reason> {
    match std::env::var(OVERRIDE).ok().as_deref() {
        Some("softbuffer") => return Some(Reason::Override),
        Some("wgpu") => return None,
        _ => {}
    }
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));
    if adapters.is_empty() {
        return Some(Reason::WgpuUnavailable);
    }
    adapters
        .iter()
        .all(|adapter| adapter.get_info().device_type == wgpu::DeviceType::Cpu)
        .then_some(Reason::SoftwareAdapters)
}

/// Presents every window through `softbuffer`.
pub(crate) struct SoftwarePresenter {
    renderer: Box<dyn ImageRenderer>,
    surfaces: HashMap<HandleId, SoftwareSurface>,
}

impl std::fmt::Debug for SoftwarePresenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SoftwarePresenter")
            .field("windows", &self.surfaces.len())
            .finish_non_exhaustive()
    }
}

impl SoftwarePresenter {
    /// Presents windows rasterised with Vello CPU, logging why software presentation was chosen.
    pub(crate) fn new(reason: Reason) -> Self {
        tracing::info!(
            presenter = "softbuffer",
            ?reason,
            "Selected Masonry presenter"
        );
        Self {
            // Resized to each frame it renders.
            renderer: Box::new(
                imaging_vello_cpu::VelloCpuRenderer::new(1, 1)
                    .expect("a 1x1 target is within Vello CPU's limits"),
            ),
            surfaces: HashMap::new(),
        }
    }

    /// Forgets a window's surface, such as when it closes or the app suspends.
    pub(crate) fn remove(&mut self, handle_id: HandleId) {
        self.surfaces.remove(&handle_id);
    }

    /// Forgets every window's surface.
    pub(crate) fn clear(&mut self) {
        self.surfaces.clear();
    }

    /// Rasterises and presents one frame of a window.
    ///
    /// `scene` is the composed window in physical pixels, and `damage` the region Masonry
    /// reports as changed since the window's previous frame.
    pub(crate) fn present(
        &mut self,
        window: &Arc<WindowHandle>,
        scene: &Scene,
        size: (u32, u32),
        scale_factor: f64,
        damage: &Damage,
    ) {
        let surface = match self.surfaces.entry(window.id()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                match SoftwareSurface::new(window.clone()) {
                    Ok(surface) => entry.insert(surface),
                    Err(err) => {
                        tracing::error!("Couldn't create a softbuffer surface: {err}");
                        return;
                    }
                }
            }
        };
        surface.present(
            self.renderer.as_mut(),
            window,
            scene,
            size,
            scale_factor,
            damage,
        );
    }
}

/// How one frame reaches the window.
#[derive(Debug, PartialEq, Eq)]
enum Presentation<'a> {
    /// The window already shows the framebuffer.
    Skip,
    /// Present the whole framebuffer.
    Full,
    /// Present only these regions.
    Regions(&'a [PixelRect]),
}

impl<'a> Presentation<'a> {
    /// Chooses how to present a frame whose `updated` regions were re-rasterised (`None` for the
    /// whole frame).
    ///
    /// Only a window system that keeps the window's contents, as Wayland does, can be sent just
    /// the changes. X11 and Win32 can discard the contents and ask for a redraw that winit merges
    /// with Masonry's own requests, so there every frame is presented in full: it is a copy, since
    /// rasterising stays limited to the damage.
    fn choose(updated: Option<&'a [PixelRect]>, needs_full: bool, retains_contents: bool) -> Self {
        match updated {
            _ if needs_full || !retains_contents => Self::Full,
            None => Self::Full,
            Some([]) => Self::Skip,
            Some(regions) => Self::Regions(regions),
        }
    }
}

/// A window presented through `softbuffer`.
struct SoftwareSurface {
    // The surface borrows the platform display from the context, so both are kept together.
    _context: softbuffer::Context<Arc<WindowHandle>>,
    surface: softbuffer::Surface<Arc<WindowHandle>, Arc<WindowHandle>>,
    framebuffer: Framebuffer,
    /// Size the surface was last resized to.
    size: Option<(NonZeroU32, NonZeroU32)>,
    /// Whether the window system keeps the presented frame, so partial presents are safe.
    retains_contents: bool,
    /// Whether the window may show something other than the framebuffer, so the next present
    /// must cover the whole window. Cleared only by a successful full present.
    needs_full_present: bool,
}

impl SoftwareSurface {
    fn new(handle: Arc<WindowHandle>) -> Result<Self, softbuffer::SoftBufferError> {
        let retains_contents = matches!(
            handle.window_handle().map(|handle| handle.as_raw()),
            Ok(RawWindowHandle::Wayland(_))
        );
        let context = softbuffer::Context::new(handle.clone())?;
        let surface = softbuffer::Surface::new(&context, handle)?;
        Ok(Self {
            _context: context,
            surface,
            framebuffer: Framebuffer::default(),
            size: None,
            retains_contents,
            needs_full_present: true,
        })
    }

    fn present(
        &mut self,
        renderer: &mut dyn ImageRenderer,
        window: &WindowHandle,
        scene: &Scene,
        size: (u32, u32),
        scale_factor: f64,
        damage: &Damage,
    ) {
        let (Some(width), Some(height)) = (NonZeroU32::new(size.0), NonZeroU32::new(size.1)) else {
            return;
        };
        let updated = match self
            .framebuffer
            .render(renderer, scene, size, scale_factor, damage)
        {
            Ok(updated) => updated,
            Err(err) => {
                tracing::error!("Couldn't rasterise the Masonry window: {err}");
                self.framebuffer.invalidate();
                return;
            }
        };
        match self.present_framebuffer(window, (width, height), updated.as_deref()) {
            Ok(Presentation::Full) => self.needs_full_present = false,
            Ok(_) => {}
            Err(err) => {
                tracing::error!("Couldn't present the softbuffer frame: {err}");
                // The window may now show something other than the framebuffer.
                self.framebuffer.invalidate();
                self.needs_full_present = true;
            }
        }
    }

    /// Copies the framebuffer into a softbuffer buffer and presents it, returning how.
    fn present_framebuffer<'a>(
        &mut self,
        window: &WindowHandle,
        (width, height): (NonZeroU32, NonZeroU32),
        updated: Option<&'a [PixelRect]>,
    ) -> Result<Presentation<'a>, softbuffer::SoftBufferError> {
        if self.size != Some((width, height)) {
            self.surface.resize(width, height)?;
            self.size = Some((width, height));
            self.needs_full_present = true;
        }
        let presentation =
            Presentation::choose(updated, self.needs_full_present, self.retains_contents);
        if presentation == Presentation::Skip {
            return Ok(presentation);
        }
        let mut buffer = self.surface.buffer_mut()?;
        let pixels = self.framebuffer.pixels();
        // A buffer of age 1 holds the previous frame, which matches the framebuffer outside what
        // was just re-rasterised. Any other buffer is new or older and gets every pixel.
        match updated {
            Some(regions) if buffer.age() == 1 => {
                let stride = width.get() as usize;
                for region in regions {
                    for row in region.y..region.bottom() {
                        let start = row as usize * stride + region.x as usize;
                        let end = start + region.width as usize;
                        buffer[start..end].copy_from_slice(&pixels[start..end]);
                    }
                }
            }
            _ => buffer.copy_from_slice(pixels),
        }
        window.pre_present_notify();
        match presentation {
            Presentation::Regions(regions) => {
                let damage: Vec<softbuffer::Rect> = regions
                    .iter()
                    .filter_map(|region| {
                        Some(softbuffer::Rect {
                            x: region.x,
                            y: region.y,
                            width: NonZeroU32::new(region.width)?,
                            height: NonZeroU32::new(region.height)?,
                        })
                    })
                    .collect();
                buffer.present_with_damage(&damage)?;
            }
            _ => buffer.present()?,
        }
        Ok(presentation)
    }
}

#[cfg(test)]
mod tests;
