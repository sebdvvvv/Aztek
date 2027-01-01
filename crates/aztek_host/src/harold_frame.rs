//! Harold's picture in a viewport: the view's render (`aztek_scene::harold::viewport`), and its image on the device, which
//! the post pass shows in place of the drawn surfaces with the view's guides over it.

use ash::vk;
use aztek_scene::harold::viewport::{Framing, ViewOptions, ViewRender};
use gpu_allocator::vulkan::{Allocation, AllocationCreateDesc, AllocationScheme};
use gpu_allocator::MemoryLocation;

use crate::core::Core;
use crate::gpu::{color_range, Buffer, Gpu, VkGpu};

const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;

struct Image {
    image: vk::Image,
    view: vk::ImageView,
    alloc: Option<Allocation>,
    staging: Buffer,
    size: (u32, u32),
}

/// An image in the rendering space: width, height and pixels.
type Pixels = (u32, u32, Vec<glam::Vec4>);

/// What a picture has of the view.
#[derive(Clone)]
struct Shown {
    pixels: Pixels,
    /// The parts rendered, x0, y0, x1, y1 in pixels, or None for all of it.
    parts: Option<Vec<[u32; 4]>>,
    /// The render's `looks` it is of.
    looks: u32,
}

pub struct HaroldFrame {
    render: ViewRender,
    /// What it last showed, kept until the next has something to show.
    image: Option<Image>,
    /// The last picture, and the colour management it was shown through.
    shown: Option<Shown>,
    color: u64,
    /// The picture there was when the region was drawn, the whole view's or earlier regions', which stays round it.
    under: Option<Shown>,
    /// A region was drawn, grown or shrunk: what is shown stays under it.
    keep: bool,
    /// The next render starts from nothing, with Default's drawing until its first picture.
    afresh: bool,
}

impl HaroldFrame {
    pub fn new(core: &mut Core) -> HaroldFrame {
        HaroldFrame { render: ViewRender::new(&mut core.s), image: None, shown: None, color: 0, under: None, keep: false, afresh: false }
    }

    /// Ends the render. The image goes with `release`.
    pub fn stop(self, core: &mut Core, gpu: &Gpu) {
        let HaroldFrame { render, image, .. } = self;
        render.stop(&mut core.s);
        if let Some(i) = image {
            destroy(gpu, i);
        }
    }

    /// Frees the image as the view closes. The render ends as it is dropped.
    pub fn release(&mut self, gpu: &Gpu) {
        if let Some(i) = self.image.take() {
            destroy(gpu, i);
        }
    }

    pub fn wants_frame(&self, core: &Core) -> bool {
        self.render.wants_frame(&core.s)
    }

    pub fn render(&self) -> &ViewRender {
        &self.render
    }

    pub fn again(&mut self) {
        self.render.again();
    }

    /// Keeps the picture there is under the region just drawn, grown or shrunk. One that is only moved leaves nothing behind.
    pub fn keep(&mut self) {
        self.keep = true;
    }

    /// Lets go of the picture there is and renders again, a region with Default's drawing round it.
    pub fn afresh(&mut self) {
        self.afresh = true;
        self.render.at_once();
    }

    pub fn status(&self) -> String {
        self.render.status()
    }

    /// Whether the picture shown covers all of the view.
    pub fn whole(&self) -> bool {
        self.shown.as_ref().is_some_and(|s| s.parts.is_none())
    }

    /// The picture shown, in the rendering space and through the imagers.
    pub fn pixels(&self) -> Option<&(u32, u32, Vec<glam::Vec4>)> {
        self.shown.as_ref().map(|s| &s.pixels)
    }

    /// The picture to show, once there is one.
    pub fn view(&self) -> Option<vk::ImageView> {
        self.image.as_ref().map(|i| i.view)
    }

    /// Follows the scene and the view, and puts what there is to show on the device. Between `begin_frame_deferred` and
    /// the frame's first pass: the last frame is done with the image, and the copy goes into this one's commands.
    pub fn update(&mut self, core: &mut Core, gpu: &Gpu, framing: &Framing, options: &ViewOptions, paused: bool) {
        self.render.set_options(options);
        self.render.set_paused(paused);
        let (whole, renders) = (self.render.region().is_none(), self.render.renders);
        if let Err(e) = self.render.update(&mut core.s, framing) {
            core.push(format!("// Warning: Harold: {e} //"), crate::core::LineKind::Warning);
        }
        let (begun, boxed) = (self.render.renders != renders, self.render.region().is_some());
        if begun && self.afresh {
            self.afresh = false;
            self.release(gpu);
            (self.shown, self.under, self.keep) = (None, None, false);
        } else if begun && boxed && (whole || self.keep) {
            self.under = self.shown.clone();
            self.keep = false;
        }
        // What is round the region would be of another scene or camera.
        if !boxed || self.under.as_ref().is_some_and(|u| u.looks != self.render.looks) {
            self.under = None;
        }
        let cm = aztek_scene::color_mgt::viewports(&mut core.s.graph);
        let fresh = self.render.take_image();
        let changed = fresh.is_some() || self.color != cm.generation;
        if let Some(i) = fresh {
            let under = self.under.as_ref().filter(|u| (u.pixels.0, u.pixels.1) == (i.0, i.1));
            let (pixels, parts) = match (under, self.render.region_pixels()) {
                (Some(u), Some(r)) => (laid_over(&u.pixels, &i, r), u.parts.clone().map(|p| with_part(p, r))),
                (_, r) => (i, r.map(|r| vec![r])),
            };
            self.shown = Some(Shown { pixels, parts, looks: self.render.looks });
        }
        if !changed {
            return;
        }
        let Some(Shown { pixels: (w, h, px), parts, .. }) = &self.shown else { return };
        let size = (*w, *h);
        // The render view's own path to the display, so the two show a radiance alike.
        let mut bytes = aztek_render::output::view_rgba8(&cm, px, 0.0, 1.0);
        // The alpha tells the post pass where he rendered.
        bytes.iter_mut().skip(3).step_by(4).for_each(|a| *a = if parts.is_none() { 255 } else { 0 });
        for r in parts.iter().flatten() {
            for y in r[1]..r[3] {
                let row = (y * size.0) as usize;
                bytes[(row + r[0] as usize) * 4..(row + r[2] as usize) * 4].iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
            }
        }
        self.color = cm.generation;
        if self.image.as_ref().is_some_and(|i| i.size != size) {
            self.release(gpu);
        }
        if self.image.is_none() {
            self.image = unsafe { create(gpu, size.0, size.1) };
        }
        if let Some(i) = &self.image {
            unsafe { upload(gpu, i, &bytes) };
        }
    }
}

/// A picture with a part of another of its size, x0, y0, x1, y1 in pixels, in its place.
fn laid_over(under: &Pixels, over: &Pixels, r: [u32; 4]) -> Pixels {
    let mut out = under.clone();
    for y in r[1]..r[3] {
        let row = (y * out.0) as usize;
        let span = row + r[0] as usize..row + r[2] as usize;
        out.2[span.clone()].copy_from_slice(&over.2[span]);
    }
    out
}

/// The parts with another, without those it covers.
fn with_part(mut parts: Vec<[u32; 4]>, r: [u32; 4]) -> Vec<[u32; 4]> {
    parts.retain(|p| p[0] < r[0] || p[1] < r[1] || p[2] > r[2] || p[3] > r[3]);
    parts.push(r);
    parts
}

unsafe fn create(gpu: &VkGpu, w: u32, h: u32) -> Option<Image> {
    let d = &gpu.device;
    let info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(FORMAT)
        .extent(vk::Extent3D { width: w, height: h, depth: 1 })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .usage(vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST);
    let image = d.create_image(&info, None).ok()?;
    let requirements = d.get_image_memory_requirements(image);
    let desc = AllocationCreateDesc { name: "harold", requirements, location: MemoryLocation::GpuOnly, linear: false, allocation_scheme: AllocationScheme::GpuAllocatorManaged };
    let made = gpu.shared.allocator.lock().unwrap().allocate(&desc);
    let Ok(alloc) = made else {
        d.destroy_image(image, None);
        return None;
    };
    let bound = d.bind_image_memory(image, alloc.memory(), alloc.offset());
    let view = bound.and_then(|_| d.create_image_view(&vk::ImageViewCreateInfo::default().image(image).view_type(vk::ImageViewType::TYPE_2D).format(FORMAT).subresource_range(color_range()), None));
    let Ok(view) = view else {
        d.destroy_image(image, None);
        let _ = gpu.shared.allocator.lock().unwrap().free(alloc);
        return None;
    };
    let staging = gpu.buffer_with(vk::BufferUsageFlags::TRANSFER_SRC, &vec![0u8; w as usize * h as usize * 4]);
    Some(Image { image, view, alloc: Some(alloc), staging, size: (w, h) })
}

unsafe fn upload(gpu: &VkGpu, i: &Image, bytes: &[u8]) {
    let Some(p) = i.staging.alloc.as_ref().and_then(|a| a.mapped_ptr()) else { return };
    let n = bytes.len().min(i.size.0 as usize * i.size.1 as usize * 4);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.as_ptr() as *mut u8, n);
    let (d, cmd) = (&gpu.device, gpu.cmd);
    let barrier = |old, new, src, dst| vk::ImageMemoryBarrier::default().image(i.image).subresource_range(color_range()).old_layout(old).new_layout(new).src_access_mask(src).dst_access_mask(dst);
    // What was there is written over whole.
    let to = barrier(vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE);
    d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &[], &[to]);
    let region = vk::BufferImageCopy::default()
        .image_subresource(vk::ImageSubresourceLayers::default().aspect_mask(vk::ImageAspectFlags::COLOR).layer_count(1))
        .image_extent(vk::Extent3D { width: i.size.0, height: i.size.1, depth: 1 });
    d.cmd_copy_buffer_to_image(cmd, i.staging.buffer, i.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[region]);
    let back = barrier(vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ);
    d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::FRAGMENT_SHADER, vk::DependencyFlags::empty(), &[], &[], &[back]);
}

fn destroy(gpu: &Gpu, mut i: Image) {
    unsafe {
        // The last frame may still read it.
        let _ = gpu.device.queue_wait_idle(gpu.queue);
        gpu.device.destroy_image_view(i.view, None);
        gpu.device.destroy_image(i.image, None);
        gpu.device.destroy_buffer(i.staging.buffer, None);
        for a in [i.alloc.take(), i.staging.alloc.take()].into_iter().flatten() {
            let _ = gpu.shared.allocator.lock().unwrap().free(a);
        }
    }
}
