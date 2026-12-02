//! Presents the CPU picture in a native window through `softbuffer`: the
//! windowed counterpart of [`SurfaceRenderer`](crate::render_wgpu::SurfaceRenderer)
//! when there is no GPU to present with.

use std::num::NonZeroU32;
use std::sync::Arc;

use winit::window::Window;

use super::SoftRenderer;
use crate::render_wgpu::{RendererError, TileCacheStats};
use schnellui::scene::{Color, Scene};
use schnellui::text::GlyphAtlas;

/// A [`SoftRenderer`] drawing into a window's `softbuffer` surface.
pub struct SoftSurface {
    renderer: SoftRenderer,
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    _context: softbuffer::Context<Arc<Window>>,
    /// Dirty rectangles of the last two frames, newest first: what a buffer
    /// presented one or two frames ago lacks.
    history: [Vec<[u32; 4]>; 2],
    /// Frames that still copy the whole picture after a resize. The history
    /// holds rectangles of the old size then, and a buffer the backend
    /// reports as one or two frames old holds a picture of the old size.
    full_copies: u8,
}

fn non_zero(v: u32) -> NonZeroU32 {
    NonZeroU32::new(v.max(1)).unwrap_or(NonZeroU32::MIN)
}

fn surface_error(e: impl std::fmt::Display) -> RendererError {
    RendererError::NoSurface(e.to_string())
}

impl SoftSurface {
    /// Connects to `window`'s display and creates a `width × height` physical
    /// buffer for it.
    pub fn new(window: Arc<Window>, width: u32, height: u32) -> Result<SoftSurface, RendererError> {
        let (width, height) = (width.max(1), height.max(1));
        let context = softbuffer::Context::new(window.clone()).map_err(surface_error)?;
        let mut surface = softbuffer::Surface::new(&context, window).map_err(surface_error)?;
        surface
            .resize(non_zero(width), non_zero(height))
            .map_err(surface_error)?;
        Ok(SoftSurface {
            renderer: SoftRenderer::new(width, height),
            surface,
            _context: context,
            history: Default::default(),
            full_copies: 2,
        })
    }

    /// The physical buffer size.
    pub fn size(&self) -> (u32, u32) {
        self.renderer.size()
    }

    /// Tiles the last frame reused and repainted.
    pub fn last_tile_cache_stats(&self) -> TileCacheStats {
        self.renderer.last_tile_cache_stats()
    }

    pub fn set_clear_color(&mut self, color: Color) {
        self.renderer.set_clear_color(color);
    }

    pub fn set_scale(&mut self, scale: f32) {
        self.renderer.set_scale(scale);
    }

    /// Resizes the buffer to a new **physical** size. No-op when unchanged.
    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == self.size() {
            return;
        }
        self.renderer.resize(width, height);
        self.full_copies = 2;
        if let Err(e) = self.surface.resize(non_zero(width), non_zero(height)) {
            eprintln!("windowed: softbuffer resize failed: {e}");
        }
    }

    /// Draws the damaged tiles of `scene` into the picture, copies what the
    /// window's buffer lacks, and presents it.
    pub fn render(&mut self, scene: &Scene, atlas: &GlyphAtlas) {
        self.renderer.render(scene, atlas);
        let [newest, older] = &mut self.history;
        std::mem::swap(newest, older);
        newest.clear();
        newest.extend_from_slice(self.renderer.last_regions());
        let (width, height) = self.renderer.size();
        let pixels = self.renderer.pixels();
        let Ok(mut buffer) = self.surface.buffer_mut() else {
            return;
        };
        if buffer.len() != pixels.len() {
            return;
        }
        match buffer.age() {
            // The buffer holds the picture as of one or two frames ago.
            age @ (1 | 2) if self.full_copies == 0 => {
                for regions in &self.history[..age as usize] {
                    copy_regions(&mut buffer, pixels, width, height, regions);
                }
            }
            _ => copy_words(&mut buffer, pixels),
        }
        self.full_copies = self.full_copies.saturating_sub(1);
        if let Err(e) = buffer.present() {
            eprintln!("windowed: softbuffer present failed: {e}");
        }
    }
}

/// Copies RGBA picture words into softbuffer's 0RGB words.
fn copy_words(dst: &mut [u32], src: &[u32]) {
    for (d, &s) in dst.iter_mut().zip(src) {
        *d = ((s & 0xFF) << 16) | (s & 0xFF00) | ((s >> 16) & 0xFF);
    }
}

/// Copies the `[x, y, w, h]` rectangles of a `width × height` picture into
/// `buffer`, clipped to the picture, so a rectangle from before a resize
/// cannot index past either slice.
fn copy_regions(buffer: &mut [u32], pixels: &[u32], width: u32, height: u32, regions: &[[u32; 4]]) {
    let stride = width as usize;
    for &[x, y, w, h] in regions {
        let x_end = x.saturating_add(w).min(width) as usize;
        let y_end = y.saturating_add(h).min(height) as usize;
        let x = x as usize;
        if x >= x_end {
            continue;
        }
        for row in y as usize..y_end {
            let span = row * stride + x..row * stride + x_end;
            if let (Some(dst), Some(src)) = (buffer.get_mut(span.clone()), pixels.get(span)) {
                copy_words(dst, src);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::copy_regions;

    #[test]
    fn regions_from_a_larger_size_are_clipped() {
        // 4 × 3 picture; the regions came from a 8 × 6 frame before a resize.
        let pixels: Vec<u32> = (0..12).map(|i| 0x00_01_02_00 | i).collect();
        let mut buffer = vec![0u32; 12];
        copy_regions(
            &mut buffer,
            &pixels,
            4,
            3,
            &[[2, 1, 6, 5], [5, 0, 2, 2], [0, 7, 1, 1]],
        );
        let swapped = |s: u32| ((s & 0xFF) << 16) | (s & 0xFF00) | ((s >> 16) & 0xFF);
        for row in 0..3 {
            for col in 0..4 {
                let i = row * 4 + col;
                let expected = if row >= 1 && col >= 2 {
                    swapped(pixels[i])
                } else {
                    0
                };
                assert_eq!(buffer[i], expected, "row {row} col {col}");
            }
        }
    }

    #[test]
    fn a_region_past_the_end_of_the_buffer_is_skipped() {
        let pixels = vec![7u32; 6];
        let mut buffer = vec![0u32; 6];
        copy_regions(&mut buffer, &pixels, 3, 2, &[[u32::MAX, u32::MAX, 5, 5]]);
        assert!(buffer.iter().all(|&w| w == 0));
    }
}
