// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use imaging::ExternalImage;
use imaging_wgpu::{TextureImageError, TextureImageRenderer};
use masonry::peniko::ImageAlphaType;
use wgpu::{TextureFormat, TextureUsages};

use super::{ExternalImageRequest, Request};

/// A renderer that samples what Vello's does: `Rgba8Unorm` textures with `COPY_SRC`.
#[derive(Default)]
struct Recorder {
    bound: Vec<(ExternalImage, wgpu::Texture)>,
}

impl Recorder {
    fn texture_for(&self, image: &ExternalImage) -> Option<&wgpu::Texture> {
        let mut bound = self.bound.iter().filter(|(bound, _)| bound == image);
        let texture = bound.next().map(|(_, texture)| texture);
        assert!(bound.next().is_none(), "one texture per image");
        texture
    }
}

impl TextureImageRenderer for Recorder {
    fn bind_image(
        &mut self,
        image: &ExternalImage,
        texture: &wgpu::Texture,
    ) -> Result<(), TextureImageError> {
        if texture.format() != TextureFormat::Rgba8Unorm {
            return Err(TextureImageError::UnsupportedFormat);
        }
        if !texture.usage().contains(TextureUsages::COPY_SRC) {
            return Err(TextureImageError::InvalidTexture("needs COPY_SRC"));
        }
        if self.texture_for(image).is_some() {
            return Err(TextureImageError::AlreadyBound);
        }
        self.bound.push((image.clone(), texture.clone()));
        Ok(())
    }

    fn unbind_image(&mut self, image: &ExternalImage) -> bool {
        let before = self.bound.len();
        self.bound.retain(|(bound, _)| bound != image);
        self.bound.len() != before
    }
}

/// A texture the size of [`image`] from wgpu's no-op backend, which needs no GPU.
fn texture(device: &wgpu::Device, format: TextureFormat) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 4,
            height: 2,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

fn device() -> wgpu::Device {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::NOOP,
        backend_options: wgpu::BackendOptions {
            noop: wgpu::NoopBackendOptions {
                enable: true,
                ..Default::default()
            },
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .unwrap();
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .unwrap()
        .0
}

fn image() -> ExternalImage {
    ExternalImage::new(4, 2, ImageAlphaType::AlphaPremultiplied)
}

fn bind(image: &ExternalImage, texture: &wgpu::Texture) -> ExternalImageRequest {
    ExternalImageRequest(Request::Bind(image.clone(), texture.clone()))
}

#[test]
fn a_binding_reaches_the_renderer_and_shows() {
    let device = device();
    let mut renderer = Recorder::default();
    let (image, texture) = (image(), texture(&device, TextureFormat::Rgba8Unorm));
    assert!(bind(&image, &texture).apply(&mut renderer, &device));
    assert_eq!(renderer.texture_for(&image), Some(&texture));
}

#[test]
fn binding_again_replaces_the_texture() {
    let device = device();
    let mut renderer = Recorder::default();
    let image = image();
    let first = texture(&device, TextureFormat::Rgba8Unorm);
    let second = texture(&device, TextureFormat::Rgba8Unorm);
    bind(&image, &first).apply(&mut renderer, &device);
    assert!(bind(&image, &second).apply(&mut renderer, &device));
    assert_eq!(renderer.texture_for(&image), Some(&second));
}

#[test]
fn a_refused_texture_shows_a_blank_one_of_the_same_size() {
    let device = device();
    let mut renderer = Recorder::default();
    let image = image();
    let working = texture(&device, TextureFormat::Rgba8Unorm);
    let refused = texture(&device, TextureFormat::Rgba8UnormSrgb);
    bind(&image, &working).apply(&mut renderer, &device);
    assert!(bind(&image, &refused).apply(&mut renderer, &device));
    let blank = renderer
        .texture_for(&image)
        .expect("an image painted unbound fails the frame");
    assert_ne!(blank, &working);
    assert_eq!(
        (blank.width(), blank.height()),
        (image.width(), image.height())
    );
}

#[test]
fn unbinding_releases_the_texture_without_drawing() {
    let device = device();
    let mut renderer = Recorder::default();
    let image = image();
    bind(&image, &texture(&device, TextureFormat::Rgba8Unorm)).apply(&mut renderer, &device);
    let unbind = ExternalImageRequest(Request::Unbind(image.clone()));
    assert!(!unbind.apply(&mut renderer, &device));
    assert_eq!(renderer.texture_for(&image), None);
}

#[test]
fn changed_contents_draw_again() {
    let device = device();
    let changed = ExternalImageRequest(Request::ContentsChanged);
    assert!(changed.apply(&mut Recorder::default(), &device));
}
