//! Desktop views and event-driven background work for Crimson Manager.
mod design;
pub mod view;
pub mod worker;
include!(concat!(env!("OUT_DIR"), "/avatars.rs"));

use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};

pub struct CpuPainter(EguiSoftwareRender);

impl Default for CpuPainter {
    fn default() -> Self {
        Self(EguiSoftwareRender::new(ColorFieldOrder::Bgra))
    }
}

impl CpuPainter {
    pub fn paint(
        &mut self,
        pixels: &mut [u32],
        width: usize,
        height: usize,
        jobs: &[egui::ClippedPrimitive],
        textures: &egui::TexturesDelta,
        scale: f32,
    ) {
        let mut buffer = BufferMutRef::new(bytemuck::cast_slice_mut(pixels), width, height);
        self.0.render(&mut buffer, jobs, textures, scale);
        // Softbuffer requires XRGB with a zero high byte on our little-endian targets.
        for pixel in pixels {
            *pixel &= 0x00ff_ffff;
        }
    }
}
