use super::color::{luts, pack};
use super::pool::{Frame, Pool, Scratch};
use super::raster::{Sources, Texels};
use super::simd::SimdLevel;
use crate::render_wgpu::instances::Instances;
use crate::render_wgpu::tile_cache::TileDamage;
use crate::render_wgpu::{encode_png, TileCacheStats};
use schnellui::scene::{Color, Scene};
use schnellui::text::GlyphAtlas;

/// The CPU renderer: rasterises a laid-out [`Scene`] into a retained RGBA8 sRGB
/// picture with SIMD kernels, no GPU adapter involved.
///
/// It consumes the same retained instance mirrors as the wgpu [`Renderer`]
/// (a paint change re-encodes only its node's slot) and the same per-tile
/// fingerprints (only tiles whose instances changed are cleared and redrawn), so a
/// steady re-render costs work proportional to what changed and allocates
/// nothing. The kernels transcribe the WGSL shaders: the output matches the GPU's
/// to within rounding, and is bit for bit the same on every machine and
/// [`SimdLevel`].
///
/// The picture is `width × height` **physical** pixels; logical geometry is
/// multiplied by the scale.
///
/// [`Renderer`]: crate::render_wgpu::Renderer
pub struct SoftRenderer {
    width: u32,
    height: u32,
    scale: f32,
    clear: Color,
    level: SimdLevel,
    inst: Instances,
    damage: TileDamage,
    /// RGBA8 pixels, bytes in memory order.
    pixels: Vec<u32>,
    /// Kernel scratch of the calling thread.
    scratch: Scratch,
    /// Threads a large repaint may use, the caller's included.
    pub(super) threads: usize,
    /// The other threads' workers, started by the first large repaint.
    pub(super) pool: Option<Pool>,
}

/// A repaint of at least this many pixels is split across threads.
const PARALLEL_MIN_PIXELS: usize = 256 * 256;
/// The most threads a repaint uses by default; past this the bands get too
/// thin to pay for the instances every band walks.
const DEFAULT_MAX_THREADS: usize = 8;

/// `SCHNELLUI_SOFT_THREADS`, else the available cores up to
/// [`DEFAULT_MAX_THREADS`].
fn default_threads() -> usize {
    if let Some(n) = std::env::var("SCHNELLUI_SOFT_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
    {
        return n.max(1);
    }
    std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(DEFAULT_MAX_THREADS)
}

impl SoftRenderer {
    /// A renderer for a `width × height` physical picture, using the widest
    /// [`SimdLevel`] this CPU supports (`SCHNELLUI_SIMD=portable` forces the
    /// portable lanes).
    pub fn new(width: u32, height: u32) -> SoftRenderer {
        SoftRenderer::with_simd_level(width, height, SimdLevel::detect())
    }

    /// Like [`SoftRenderer::new`] with an explicit lane implementation. A level
    /// the CPU lacks falls back to [`SimdLevel::Portable`].
    pub fn with_simd_level(width: u32, height: u32, level: SimdLevel) -> SoftRenderer {
        let (width, height) = (width.max(1), height.max(1));
        // Build the colour tables now rather than inside the first frame.
        let _ = luts();
        SoftRenderer {
            width,
            height,
            scale: 1.0,
            clear: Color::default(),
            level: level.supported(),
            inst: Instances::default(),
            damage: TileDamage::new(width, height),
            pixels: vec![0; width as usize * height as usize],
            scratch: Scratch::default(),
            threads: default_threads(),
            pool: None,
        }
    }

    /// Sets how many threads a large repaint may use, the calling thread
    /// included; 1 draws every frame on the caller. The default is
    /// `SCHNELLUI_SOFT_THREADS`, else the available cores up to 8. Small repaints
    /// always stay on the caller. The picture does not depend on the count.
    pub fn set_threads(&mut self, threads: usize) {
        let threads = threads.max(1);
        if threads != self.threads {
            self.threads = threads;
            self.pool = None;
        }
    }

    /// The lane implementation in use.
    pub fn simd_level(&self) -> SimdLevel {
        self.level
    }

    /// The picture dimensions.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Sets the background colour every frame starts from.
    pub fn set_clear_color(&mut self, color: Color) {
        self.clear = color;
    }

    /// Sets the logical->physical scale (SOUL §7.1 `--scale`).
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
    }

    /// Resizes the picture to a new **physical** size (a grow event, may
    /// allocate). The next frame repaints every tile. No-op when unchanged.
    pub fn resize(&mut self, width: u32, height: u32) {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == (self.width, self.height) {
            return;
        }
        self.width = width;
        self.height = height;
        self.pixels.clear();
        self.pixels.resize(width as usize * height as usize, 0);
        self.damage = TileDamage::new(width, height);
    }

    /// Forgets the picture, so the next frame repaints every tile.
    #[cfg(test)]
    pub(crate) fn invalidate(&mut self) {
        self.damage.invalidate();
    }

    /// Tiles the last frame reused (hits) and repainted (rasterized).
    pub fn last_tile_cache_stats(&self) -> TileCacheStats {
        self.damage.stats
    }

    /// Brings the picture up to date with `scene` and returns it as tightly packed
    /// RGBA8 rows. Allocates nothing once the scene's instance slots and the
    /// scratch have grown to size and, for large repaints, the worker threads
    /// have started.
    pub fn render(&mut self, scene: &Scene, atlas: &GlyphAtlas) -> &[u8] {
        self.inst.prepare(scene);
        let regions = self
            .damage
            .plan(&self.inst, scene, atlas, self.scale, self.clear);
        if regions.is_empty() {
            return self.frame();
        }
        let images = scene.images();
        let src = Sources {
            glyphs: Texels {
                data: atlas.pixels(),
                width: atlas.width(),
                height: atlas.height(),
            },
            colors: Texels {
                data: atlas.color_pixels(),
                width: atlas.color_width(),
                height: atlas.color_height(),
            },
            images: Texels {
                data: images.pixels(),
                width: images.width(),
                height: images.height(),
            },
        };
        let c = self.clear;
        let clear = pack(c.r, c.g, c.b, c.a);
        let first = regions.iter().map(|r| r[1] as usize).min().unwrap_or(0);
        let end = regions
            .iter()
            .map(|r| (r[1] + r[3]) as usize)
            .max()
            .unwrap_or(0)
            .min(self.height as usize)
            .max(first);
        let area: usize = regions.iter().map(|r| r[2] as usize * r[3] as usize).sum();
        let mut frame = Frame {
            level: self.level,
            pixels: self.pixels.as_mut_ptr(),
            width: self.width as usize,
            scale: self.scale,
            clear,
            // SAFETY: the planes outlive this call, and so does every use of
            // the frame: `Pool::run` returns only after all bands are drawn.
            src: unsafe { std::mem::transmute::<Sources<'_>, Sources<'static>>(src) },
            inst: &self.inst,
            regions: regions.as_ptr(),
            region_count: regions.len(),
            first,
            end,
            band: (end - first).max(1),
        };
        if self.threads > 1 && area >= PARALLEL_MIN_PIXELS {
            let pool = self.pool.get_or_insert_with(|| Pool::new(self.threads - 1));
            if pool.workers() > 0 {
                // A few bands per thread, so a thread slowed by other work
                // leaves its share to the rest.
                frame.band = (end - first).div_ceil((pool.workers() + 1) * 3).max(16);
                // SAFETY: `self` is borrowed mutably for the call, so nothing
                // else reads the pixels, and the instances and regions are not
                // touched until `run` returns.
                unsafe { pool.run(frame, &mut self.scratch) };
                return self.frame();
            }
        }
        // SAFETY: as above, with the caller drawing the single band.
        unsafe { frame.draw_band(0, &mut self.scratch) };
        self.frame()
    }

    /// The picture's pixel words (RGBA bytes in memory order).
    pub(crate) fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// The physical rectangles the last frame repainted.
    pub(crate) fn last_regions(&self) -> &[[u32; 4]] {
        self.damage.regions()
    }

    /// The picture as of the last [`SoftRenderer::render`]: tightly packed RGBA8.
    pub fn frame(&self) -> &[u8] {
        bytemuck::cast_slice(&self.pixels)
    }

    /// Renders one frame and returns a copy of its RGBA8 bytes.
    pub fn render_rgba8(&mut self, scene: &Scene, atlas: &GlyphAtlas) -> Vec<u8> {
        self.render(scene, atlas).to_vec()
    }

    /// Renders one frame and encodes it as PNG bytes.
    pub fn render_to_png(&mut self, scene: &Scene, atlas: &GlyphAtlas) -> Vec<u8> {
        let (w, h) = (self.width, self.height);
        encode_png(self.render(scene, atlas), w, h)
    }
}
