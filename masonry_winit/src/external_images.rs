// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! An app's own wgpu textures, shown wherever widgets paint an [`ExternalImage`].

use imaging::ExternalImage;
use imaging_wgpu::{TextureImageError, TextureImageRenderer, validate_image_texture};

use crate::app::{EventLoopProxy, MasonryUserEvent};

/// Binds an app's own wgpu textures to [`ExternalImage`]s, so that widgets painting
/// those images show the textures.
///
/// Masonry passes this in [`WgpuContext`](crate::app::WgpuContext), so it exists only
/// while windows render through wgpu. It can be cloned and sent to any thread. Each
/// request reaches the event loop in order with the app's other events, such as a
/// Xilem app's messages, and takes effect before the next frame renders. A widget
/// must not paint an image before its binding is requested, or after its unbinding:
/// send the binding before the message that shows the image, and the unbinding after
/// the one that stops showing it, from the same thread.
///
/// Textures must come from Masonry's device, and their contents stay live: write
/// them on Masonry's queue, then call [`contents_changed`](Self::contents_changed).
/// A texture the renderer can't sample shows as a blank image of the same size, and
/// the reason is logged; Vello's renderer samples `Rgba8Unorm` textures with
/// `COPY_SRC` usage.
#[derive(Clone, Debug)]
pub struct ExternalImages {
    proxy: EventLoopProxy,
}

/// A request from [`ExternalImages`], which an app running its own event loop forwards
/// to [`MasonryState::handle_user_event`](crate::app::MasonryState::handle_user_event)
/// inside [`MasonryUserEvent::ExternalImage`].
#[derive(Debug)]
pub struct ExternalImageRequest(Request);

#[derive(Debug)]
enum Request {
    Bind(ExternalImage, wgpu::Texture),
    Unbind(ExternalImage),
    ContentsChanged,
}

impl ExternalImages {
    pub(crate) fn new(proxy: EventLoopProxy) -> Self {
        Self { proxy }
    }

    /// Shows `texture` wherever `image` is painted, in place of any texture bound
    /// to it before.
    ///
    /// # Errors
    ///
    /// Returns an error if the texture's size or layout can't back the image.
    pub fn bind(
        &self,
        image: ExternalImage,
        texture: wgpu::Texture,
    ) -> Result<(), TextureImageError> {
        validate_image_texture(&image, &texture)?;
        self.send(Request::Bind(image, texture));
        Ok(())
    }

    /// Releases the texture bound to `image`. Call it once no widget paints `image`.
    pub fn unbind(&self, image: ExternalImage) {
        self.send(Request::Unbind(image));
    }

    /// Draws every window again, after the app wrote new contents into a bound texture.
    pub fn contents_changed(&self) {
        self.send(Request::ContentsChanged);
    }

    fn send(&self, request: Request) {
        let event = MasonryUserEvent::ExternalImage(ExternalImageRequest(request));
        if self.proxy.send_event(event).is_err() {
            tracing::debug!("External image request after the event loop closed");
        }
    }
}

impl ExternalImageRequest {
    /// Applies this request to `renderer`. Returns whether windows must draw again.
    pub(crate) fn apply(
        self,
        renderer: &mut dyn TextureImageRenderer,
        device: &wgpu::Device,
    ) -> bool {
        match self.0 {
            Request::Bind(image, texture) => {
                renderer.unbind_image(&image);
                if let Err(err) = renderer.bind_image(&image, &texture) {
                    tracing::error!("External image shows blank: its texture was refused: {err}");
                    // An image painted with nothing bound fails the whole frame.
                    if let Err(err) = renderer.bind_image(&image, &blank(device, &image)) {
                        tracing::error!("External image has no texture: {err}");
                    }
                }
                true
            }
            Request::Unbind(image) => {
                renderer.unbind_image(&image);
                false
            }
            Request::ContentsChanged => true,
        }
    }
}

/// A transparent texture the size of `image`, in the format renderers commonly sample.
fn blank(device: &wgpu::Device, image: &ExternalImage) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("blank external image"),
        size: wgpu::Extent3d {
            width: image.width(),
            height: image.height(),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

#[cfg(test)]
mod tests;
