//! Worker threads that split a large repaint into bands of picture rows.
//!
//! A band owns whole rows, so each thread writes pixels no other thread
//! touches, and every kernel decides each pixel from its position alone: a
//! frame drawn in bands is byte for byte the frame drawn in one pass. Threads
//! start with the first large repaint and then wait on a condition variable;
//! handing them a frame allocates nothing.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use super::color::luts;
use super::raster::{self, BlendMemo, Raster, Sources};
use super::simd::SimdLevel;
use crate::render_wgpu::instances::Instances;

/// Per-thread kernel scratch: texel columns and the text blend memo.
#[derive(Default)]
pub(crate) struct Scratch {
    pub(crate) cols: Vec<i32>,
    pub(crate) memo: BlendMemo,
}

/// One frame's work, as raw views of the renderer's state. The views are valid
/// only while [`Pool::run`] (or [`Frame::draw_band`] on the caller's thread)
/// runs, which holds the renderer borrowed for that long.
#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub(crate) level: SimdLevel,
    pub(crate) pixels: *mut u32,
    pub(crate) width: usize,
    pub(crate) scale: f32,
    pub(crate) clear: u32,
    pub(crate) src: Sources<'static>,
    pub(crate) inst: *const Instances,
    pub(crate) regions: *const [u32; 4],
    pub(crate) region_count: usize,
    /// Rows `[first, end)` hold every region; band `i` is
    /// `first + i * band ..`, cut at `end`.
    pub(crate) first: usize,
    pub(crate) end: usize,
    pub(crate) band: usize,
}

// SAFETY: a `Frame` is only dereferenced inside `draw_band`, whose contract
// gives each caller exclusive rows; the instances, regions and texel planes are
// only read.
unsafe impl Send for Frame {}
unsafe impl Sync for Frame {}

impl Frame {
    pub(crate) fn bands(&self) -> usize {
        (self.end - self.first).div_ceil(self.band)
    }

    /// Clears and draws the parts of every region inside band `i`.
    ///
    /// # Safety
    ///
    /// The pointers must be live for the call, the picture must hold row
    /// `self.end - 1`, and no other code may access band `i`'s rows meanwhile.
    pub(crate) unsafe fn draw_band(&self, i: usize, scratch: &mut Scratch) {
        let y0 = self.first + i * self.band;
        let y1 = (y0 + self.band).min(self.end);
        if y0 >= y1 {
            return;
        }
        // SAFETY: the caller's contract.
        let (pixels, inst, regions) = unsafe {
            (
                std::slice::from_raw_parts_mut(
                    self.pixels.add(y0 * self.width),
                    (y1 - y0) * self.width,
                ),
                &*self.inst,
                std::slice::from_raw_parts(self.regions, self.region_count),
            )
        };
        // A glyph or image spans at most the picture's width: growing the
        // columns now, once per size, keeps a thread that first meets a wide
        // one in a later frame from allocating then.
        scratch.cols.reserve(self.width);
        let mut raster = Raster {
            pixels,
            row0: y0,
            width: self.width,
            scale: self.scale,
            src: self.src,
            cols: &mut scratch.cols,
            memo: &mut scratch.memo,
            luts: luts(),
        };
        for &[x, y, w, h] in regions {
            let top = (y as usize).max(y0);
            let bottom = ((y + h) as usize).min(y1);
            if top < bottom {
                let part = [x, top as u32, w, (bottom - top) as u32];
                raster::draw(self.level, &mut raster, inst, part, self.clear);
            }
        }
    }
}

#[derive(Default)]
struct State {
    /// The frame being drawn; `None` between frames.
    frame: Option<Frame>,
    /// Bands handed out and bands drawn of `frame`.
    claimed: usize,
    drawn: usize,
    panicked: bool,
    shutdown: bool,
}

impl State {
    /// The next undrawn band of the current frame, if any is left.
    fn claim(&mut self) -> Option<(Frame, usize)> {
        let frame = self.frame?;
        (self.claimed < frame.bands()).then(|| {
            self.claimed += 1;
            (frame, self.claimed - 1)
        })
    }
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    start: Condvar,
    done: Condvar,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Draws one claimed band and counts it, waking the caller of
    /// [`Pool::run`] after the last one. Returns the lock for the next claim.
    fn draw<'a>(
        &'a self,
        frame: Frame,
        band: usize,
        scratch: &mut Scratch,
    ) -> MutexGuard<'a, State> {
        // SAFETY: a band is claimed by exactly one thread, and `Pool::run`
        // keeps the frame's state borrowed until every claimed band is drawn.
        let ok = catch_unwind(AssertUnwindSafe(|| unsafe {
            frame.draw_band(band, scratch)
        }))
        .is_ok();
        let mut state = self.lock();
        state.panicked |= !ok;
        state.drawn += 1;
        if state.drawn == frame.bands() {
            self.done.notify_all();
        }
        state
    }
}

/// The worker threads.
pub(crate) struct Pool {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

impl Pool {
    /// Starts up to `count` workers; fewer when the system refuses threads.
    pub(crate) fn new(count: usize) -> Pool {
        let shared = Arc::new(Shared::default());
        let mut workers = Vec::with_capacity(count);
        for n in 0..count {
            let shared = shared.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("schnellui-soft-{n}"))
                .spawn(move || worker(&shared));
            match spawned {
                Ok(handle) => workers.push(handle),
                Err(_) => break,
            }
        }
        Pool { shared, workers }
    }

    /// Worker threads besides the caller's.
    pub(crate) fn workers(&self) -> usize {
        self.workers.len()
    }

    /// Draws every band of `frame`, on the calling thread and whichever
    /// workers wake in time, and returns when all are drawn. A worker that wakes
    /// late finds nothing left, so a busy machine costs no waiting for it. A
    /// kernel panic on a worker is raised here.
    ///
    /// # Safety
    ///
    /// `frame`'s pointers must be live and its rows unaliased until this
    /// returns.
    pub(crate) unsafe fn run(&self, frame: Frame, scratch: &mut Scratch) {
        let shared = &*self.shared;
        let mut state = shared.lock();
        *state = State {
            frame: Some(frame),
            ..State::default()
        };
        shared.start.notify_all();
        while let Some((frame, band)) = state.claim() {
            drop(state);
            state = shared.draw(frame, band, scratch);
        }
        while state.drawn < frame.bands() {
            state = shared.done.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        state.frame = None;
        let panicked = std::mem::take(&mut state.panicked);
        drop(state);
        assert!(!panicked, "a CPU raster band panicked");
    }
}

fn worker(shared: &Shared) {
    let mut scratch = Scratch::default();
    let mut state = shared.lock();
    loop {
        if state.shutdown {
            return;
        }
        match state.claim() {
            Some((frame, band)) => {
                drop(state);
                state = shared.draw(frame, band, &mut scratch);
            }
            None => state = shared.start.wait(state).unwrap_or_else(|e| e.into_inner()),
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.shared.lock().shutdown = true;
        self.shared.start.notify_all();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}
