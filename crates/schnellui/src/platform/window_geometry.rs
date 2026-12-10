//! Saving and restoring where a window sits.
//!
//! [`WindowGeometry`] is what an app stores between runs: the inner size, the
//! outer position, whether the window was maximized or full screen, and the
//! monitor it was on. [`clamp_geometry`] checks a saved geometry against the
//! monitors that exist now and says what to open with. The windowed host uses
//! both: set one with `App::set_window_geometry`, listen with
//! `App::on_window_geometry_changed`, or let `App::persist_window_geometry`
//! do both with a JSON file.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a window must sit still before its geometry is reported.
pub(crate) const GEOMETRY_DEBOUNCE: Duration = Duration::from_millis(500);

/// How much of a window's top edge must be on a monitor, in logical pixels, for
/// the user to be able to grab it.
const MIN_VISIBLE_TOP_EDGE: f64 = 48.0;

/// Where a window sits, in a form an app can save and load.
///
/// While the window is maximized or full screen, `size` and `position` keep the
/// last normal values, so restoring a maximized window and then unmaximizing it
/// gives the user's size back.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowGeometry {
    /// The inner size in logical pixels.
    pub size: (f32, f32),
    /// The outer position of the window's top left corner in physical pixels.
    /// `None` where it cannot be read, as on Wayland.
    #[serde(default)]
    pub position: Option<(i32, i32)>,
    /// Whether the window was maximized.
    #[serde(default)]
    pub maximized: bool,
    /// Whether the window was full screen.
    #[serde(default)]
    pub fullscreen: bool,
    /// The name of the monitor the window was on, when the system gave one.
    #[serde(default)]
    pub monitor: Option<String>,
    /// The scale factor of that monitor when this was saved.
    #[serde(default = "default_scale")]
    pub scale_factor: f64,
}

fn default_scale() -> f64 {
    1.0
}

impl WindowGeometry {
    /// A normal window of `width` by `height` logical pixels at the system's
    /// choice of position.
    #[must_use]
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            size: (width, height),
            position: None,
            maximized: false,
            fullscreen: false,
            monitor: None,
            scale_factor: 1.0,
        }
    }

    /// Sets the outer position in physical pixels.
    #[must_use]
    pub fn position(mut self, x: i32, y: i32) -> Self {
        self.position = Some((x, y));
        self
    }

    /// Sets whether the window opens maximized.
    #[must_use]
    pub fn maximized(mut self, maximized: bool) -> Self {
        self.maximized = maximized;
        self
    }

    /// Sets whether the window opens full screen.
    #[must_use]
    pub fn fullscreen(mut self, fullscreen: bool) -> Self {
        self.fullscreen = fullscreen;
        self
    }

    /// Reads a geometry saved with [`WindowGeometry::save`]. A missing,
    /// unreadable or corrupt file gives `None`.
    #[must_use]
    pub fn load(path: impl AsRef<Path>) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Writes the geometry as JSON. The data goes to a temporary file next to
    /// `path` (with the process id in its name) first and is renamed over it, so a crash never leaves half a file.
    /// Creates the parent directories.
    pub fn save(&self, path: impl AsRef<Path>) -> std::io::Result<()> {
        let path = path.as_ref();
        if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        let mut tmp = path.as_os_str().to_owned();
        // The process id keeps two running copies from renaming each other's
        // half-written file.
        tmp.push(format!(".{}.tmp", std::process::id()));
        let tmp = std::path::PathBuf::from(tmp);
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

/// A monitor as the clamping sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorInfo {
    /// The system's name for the monitor.
    pub name: Option<String>,
    /// The top left corner in physical pixels of the desktop.
    pub position: (i32, i32),
    /// The size in physical pixels.
    pub size: (u32, u32),
    /// Physical pixels per logical pixel.
    pub scale_factor: f64,
}

/// What a window should open with, after [`clamp_geometry`].
#[derive(Clone, Debug, PartialEq)]
pub struct RestoredGeometry {
    /// The inner size in logical pixels.
    pub size: (f32, f32),
    /// The outer position in physical pixels, or `None` to let the system place the window.
    pub position: Option<(i32, i32)>,
    /// Open maximized.
    pub maximized: bool,
    /// Open full screen.
    pub fullscreen: bool,
}

/// Checks a saved geometry against the monitors that exist now.
///
/// The position is dropped when the monitor it was saved on is gone, or when
/// less than 48 logical pixels of the window's top edge would be on any
/// monitor, since the user could not grab the title bar. The size is clamped
/// to the largest monitor. With `can_position` false (Wayland, which neither
/// reads nor sets positions) the position is always dropped. An empty monitor
/// list means the monitors are unknown: the size is kept and the position
/// dropped. Returns `None` when the saved size is not usable.
///
/// `scale` is the host's physical pixels per logical pixel (the app scale),
/// the unit the saved size is in. Monitor sizes are compared in physical
/// pixels through it; [`MonitorInfo::scale_factor`] is not used here.
#[must_use]
pub fn clamp_geometry(
    saved: &WindowGeometry,
    monitors: &[MonitorInfo],
    can_position: bool,
    scale: f64,
) -> Option<RestoredGeometry> {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let (mut width, mut height) = saved.size;
    if !(width.is_finite() && height.is_finite() && width >= 1.0 && height >= 1.0) {
        return None;
    }
    let mut position = saved.position.filter(|_| can_position);
    if monitors.is_empty() {
        position = None;
    } else {
        // The largest monitor by area, in the app's logical px.
        let logical = |m: &MonitorInfo| (m.size.0 as f64 / scale, m.size.1 as f64 / scale);
        let (max_w, max_h) = monitors
            .iter()
            .map(logical)
            .max_by(|a, b| (a.0 * a.1).total_cmp(&(b.0 * b.1)))
            .unwrap_or((width as f64, height as f64));
        width = width.min(max_w.max(1.0) as f32);
        height = height.min(max_h.max(1.0) as f32);
        if let Some((x, y)) = position {
            let monitor_gone = saved
                .monitor
                .as_ref()
                .is_some_and(|name| !monitors.iter().any(|m| m.name.as_ref() == Some(name)));
            let grabbable = monitors.iter().any(|m| {
                let (mx, my) = (m.position.0 as i64, m.position.1 as i64);
                let (mw, mh) = (m.size.0 as i64, m.size.1 as i64);
                if (y as i64) < my || (y as i64) >= my + mh {
                    return false;
                }
                let left = (x as i64).max(mx);
                let right = (x as i64 + (width as f64 * scale) as i64).min(mx + mw);
                (right - left) as f64 >= MIN_VISIBLE_TOP_EDGE * scale
            });
            if monitor_gone || !grabbable {
                position = None;
            }
        }
    }
    Some(RestoredGeometry {
        size: (width, height),
        position,
        maximized: saved.maximized,
        fullscreen: saved.fullscreen,
    })
}

/// What the host saw of a window.
#[derive(Clone, Debug)]
pub(crate) struct Observed {
    pub(crate) size: (f32, f32),
    pub(crate) position: Option<(i32, i32)>,
    pub(crate) maximized: bool,
    pub(crate) fullscreen: bool,
    pub(crate) monitor: Option<String>,
    pub(crate) scale_factor: f64,
}

impl From<Observed> for WindowGeometry {
    fn from(seen: Observed) -> Self {
        Self {
            size: seen.size,
            position: seen.position,
            maximized: seen.maximized,
            fullscreen: seen.fullscreen,
            monitor: seen.monitor,
            scale_factor: seen.scale_factor,
        }
    }
}

/// A window's normal inner size and outer position.
type NormalRect = ((f32, f32), Option<(i32, i32)>);

/// Follows one window's geometry and says when to report it.
#[derive(Default)]
pub(crate) struct GeometryTracker {
    /// A geometry to open the window with, taken when it opens.
    pub(crate) pending: Option<WindowGeometry>,
    current: Option<WindowGeometry>,
    /// The normal (not maximized, not full screen) size and position as of
    /// the last idle pass. Platforms send `Moved` with the maximized rect
    /// before the `Resized` that says the window is maximized, so the switch
    /// to maximized takes its normal geometry from here, not from `current`.
    settled: Option<NormalRect>,
    due: Option<Instant>,
    /// Set once the final report went out, so a second quit path reports nothing.
    finished: bool,
}

impl GeometryTracker {
    /// The geometry as of the last observation.
    pub(crate) fn current(&self) -> Option<&WindowGeometry> {
        self.current.as_ref()
    }

    /// Sets the starting geometry without scheduling a report.
    pub(crate) fn seed(&mut self, geometry: WindowGeometry) {
        if !geometry.maximized && !geometry.fullscreen {
            self.settled = Some((geometry.size, geometry.position));
        }
        self.current = Some(geometry);
        self.due = None;
        self.finished = false;
    }

    /// Remembers the current normal geometry. The host calls this in each
    /// idle pass, after the events of one change have all arrived. Copies two
    /// small values; never allocates.
    pub(crate) fn settle(&mut self) {
        if let Some(current) = &self.current {
            if !current.maximized && !current.fullscreen {
                self.settled = Some((current.size, current.position));
            }
        }
    }

    /// Records what the window looks like now. Schedules a report when it
    /// differs from the last geometry. While maximized or full screen, the
    /// size and position stay at the last normal values.
    pub(crate) fn observe(&mut self, now: Instant, seen: Observed) {
        let mut next = WindowGeometry {
            size: seen.size,
            position: seen.position,
            maximized: seen.maximized,
            fullscreen: seen.fullscreen,
            monitor: seen.monitor,
            scale_factor: seen.scale_factor,
        };
        if let Some(previous) = &self.current {
            if next.maximized || next.fullscreen {
                let was_normal = !previous.maximized && !previous.fullscreen;
                match self.settled {
                    Some((size, position)) if was_normal => {
                        next.size = size;
                        next.position = position;
                    }
                    _ => {
                        next.size = previous.size;
                        next.position = previous.position;
                    }
                }
            } else if next.position.is_none() {
                next.position = previous.position;
            }
            if next.monitor.is_none() {
                next.monitor = previous.monitor.clone();
            }
        }
        if self.current.as_ref() != Some(&next) {
            self.current = Some(next);
            self.due = Some(now + GEOMETRY_DEBOUNCE);
        }
    }

    /// When the next report is due.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// The geometry to report if the debounce has elapsed.
    pub(crate) fn take_due(&mut self, now: Instant) -> Option<WindowGeometry> {
        match self.due {
            Some(due) if now >= due => {
                self.due = None;
                self.current.clone()
            }
            _ => None,
        }
    }

    /// The geometry to report as the window closes. `None` after the first
    /// call, so the several quit paths report a window once.
    pub(crate) fn finish(&mut self) -> Option<WindowGeometry> {
        self.due = None;
        if self.finished {
            return None;
        }
        self.finished = true;
        self.current.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, x: i32, y: i32, w: u32, h: u32, scale: f64) -> MonitorInfo {
        MonitorInfo {
            name: Some(name.into()),
            position: (x, y),
            size: (w, h),
            scale_factor: scale,
        }
    }

    fn saved() -> WindowGeometry {
        let mut g = WindowGeometry::new(800.0, 600.0).position(100, 100);
        g.monitor = Some("A".into());
        g
    }

    #[test]
    fn a_reopened_window_reports_on_close_again() {
        let mut tracker = GeometryTracker::default();
        tracker.seed(WindowGeometry::new(800.0, 600.0));
        assert!(tracker.finish().is_some());
        assert!(tracker.finish().is_none());
        tracker.seed(WindowGeometry::new(900.0, 700.0));
        assert_eq!(tracker.finish().map(|g| g.size), Some((900.0, 700.0)));
    }

    #[test]
    fn a_geometry_on_a_present_monitor_is_kept() {
        let monitors = [monitor("A", 0, 0, 1920, 1080, 1.0)];
        let got = clamp_geometry(&saved().maximized(true), &monitors, true, 1.0).unwrap();
        assert_eq!(got.size, (800.0, 600.0));
        assert_eq!(got.position, Some((100, 100)));
        assert!(got.maximized);
    }

    #[test]
    fn a_missing_monitor_drops_the_position() {
        let monitors = [monitor("B", 0, 0, 1920, 1080, 1.0)];
        let got = clamp_geometry(&saved(), &monitors, true, 1.0).unwrap();
        assert_eq!(got.position, None);
        assert_eq!(got.size, (800.0, 600.0));
    }

    #[test]
    fn a_title_bar_off_screen_drops_the_position() {
        let monitors = [monitor("A", 0, 0, 1920, 1080, 1.0)];
        for (x, y) in [(5000, 100), (100, 2000), (100, -300), (-790, 100)] {
            let got = clamp_geometry(&saved().position(x, y), &monitors, true, 1.0).unwrap();
            assert_eq!(got.position, None, "{x},{y}");
        }
        // 60 logical px of the top edge are still on the monitor.
        let got = clamp_geometry(&saved().position(-740, 10), &monitors, true, 1.0).unwrap();
        assert_eq!(got.position, Some((-740, 10)));
    }

    #[test]
    fn any_monitor_may_hold_the_title_bar() {
        let monitors = [
            monitor("A", 0, 0, 1920, 1080, 1.0),
            monitor("B", 1920, 0, 1920, 1080, 1.0),
        ];
        let mut g = saved().position(2500, 50);
        g.monitor = Some("B".into());
        assert_eq!(
            clamp_geometry(&g, &monitors, true, 1.0).unwrap().position,
            Some((2500, 50))
        );
    }

    #[test]
    fn an_oversize_window_shrinks_to_the_largest_monitor() {
        let monitors = [
            monitor("A", 0, 0, 1280, 720, 1.0),
            monitor("B", 1280, 0, 2560, 1440, 1.5),
        ];
        let big = WindowGeometry::new(5000.0, 4000.0);
        // App scale 1: B's 2560x1440 physical px are 2560x1440 app px,
        // whatever the monitor's own scale.
        let got = clamp_geometry(&big, &monitors, true, 1.0).unwrap();
        assert_eq!(got.size, (2560.0, 1440.0));
        assert_eq!(got.position, None);
        // A window the user left at 2000x1200 physical comes back unchanged.
        let got =
            clamp_geometry(&WindowGeometry::new(2000.0, 1200.0), &monitors, true, 1.0).unwrap();
        assert_eq!(got.size, (2000.0, 1200.0));
        // App scale 2 on the same monitors: at most 1280x720 app px fit.
        let got = clamp_geometry(&big, &monitors, true, 2.0).unwrap();
        assert_eq!(got.size, (1280.0, 720.0));
    }

    #[test]
    fn a_scale_change_keeps_the_logical_size() {
        // The monitor's own scale (1) differs from the app scale (2).
        let monitors = [monitor("A", 0, 0, 1920, 1080, 1.0)];
        let mut g = saved().position(100, 100);
        g.scale_factor = 1.0;
        let got = clamp_geometry(&g, &monitors, true, 2.0).unwrap();
        assert_eq!(got.size, (800.0, 540.0));
        assert_eq!(got.position, Some((100, 100)));
        // A saved 1900x1000 would open at 3800x2000 physical: it shrinks to
        // the monitor's 960x540 app px.
        let got =
            clamp_geometry(&WindowGeometry::new(1900.0, 1000.0), &monitors, true, 2.0).unwrap();
        assert_eq!(got.size, (960.0, 540.0));
        // The top edge is 1600 physical px wide at app scale 2; at x 1860
        // only 60 physical px (30 app px) are on the monitor, under 48 * 2.
        let got = clamp_geometry(&g.clone().position(1860, 100), &monitors, true, 2.0).unwrap();
        assert_eq!(got.position, None);
        // The same spot keeps its position at app scale 1 (60 >= 48).
        let got = clamp_geometry(&g.clone().position(1860, 100), &monitors, true, 1.0).unwrap();
        assert_eq!(got.position, Some((1860, 100)));
    }

    #[test]
    fn wayland_has_no_position() {
        let monitors = [monitor("A", 0, 0, 1920, 1080, 1.0)];
        let got = clamp_geometry(&saved().maximized(true), &monitors, false, 1.0).unwrap();
        assert_eq!(got.position, None);
        assert_eq!(got.size, (800.0, 600.0));
        assert!(got.maximized);
    }

    #[test]
    fn unknown_monitors_keep_the_size_only() {
        let got = clamp_geometry(&saved(), &[], true, 1.0).unwrap();
        assert_eq!(got.position, None);
        assert_eq!(got.size, (800.0, 600.0));
    }

    #[test]
    fn an_unusable_size_is_refused() {
        assert!(clamp_geometry(&WindowGeometry::new(f32::NAN, 10.0), &[], true, 1.0).is_none());
        assert!(clamp_geometry(&WindowGeometry::new(0.0, 10.0), &[], true, 1.0).is_none());
    }

    fn observed(w: f32, h: f32, maximized: bool) -> Observed {
        Observed {
            size: (w, h),
            position: Some((10, 10)),
            maximized,
            fullscreen: false,
            monitor: None,
            scale_factor: 1.0,
        }
    }

    #[test]
    fn a_change_is_due_after_the_debounce() {
        let mut t = GeometryTracker::default();
        let t0 = Instant::now();
        t.observe(t0, observed(400.0, 300.0, false));
        assert_eq!(t.deadline(), Some(t0 + GEOMETRY_DEBOUNCE));
        assert!(t.take_due(t0 + Duration::from_millis(499)).is_none());
        // A later change pushes the report back.
        let t1 = t0 + Duration::from_millis(400);
        t.observe(t1, observed(500.0, 300.0, false));
        assert!(t.take_due(t0 + GEOMETRY_DEBOUNCE).is_none());
        let got = t.take_due(t1 + GEOMETRY_DEBOUNCE).unwrap();
        assert_eq!(got.size, (500.0, 300.0));
        assert!(t.deadline().is_none());
        // The same observation again schedules nothing.
        t.observe(t1, observed(500.0, 300.0, false));
        assert!(t.deadline().is_none());
    }

    #[test]
    fn maximizing_keeps_the_normal_size() {
        let mut t = GeometryTracker::default();
        let now = Instant::now();
        t.observe(now, observed(400.0, 300.0, false));
        t.observe(now, observed(1920.0, 1080.0, true));
        let got = t.finish().unwrap();
        assert!(got.maximized);
        assert_eq!(got.size, (400.0, 300.0));
        t.observe(now, observed(450.0, 320.0, false));
        assert_eq!(t.current().unwrap().size, (450.0, 320.0));
    }

    #[test]
    fn a_geometry_round_trips_through_a_file() {
        let dir = std::env::temp_dir().join(format!("schnellui-geom-{}", std::process::id()));
        let path = dir.join("nested").join("window.json");
        let _ = std::fs::remove_dir_all(&dir);
        // Missing.
        assert_eq!(WindowGeometry::load(&path), None);
        let g = saved().maximized(true);
        g.save(&path).unwrap();
        assert_eq!(WindowGeometry::load(&path), Some(g.clone()));
        assert!(
            !path
                .with_extension(format!("json.{}.tmp", std::process::id()))
                .exists(),
            "temp file renamed"
        );
        // Corrupt.
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(WindowGeometry::load(&path), None);
        // Saving over a corrupt file works.
        g.save(&path).unwrap();
        assert_eq!(WindowGeometry::load(&path), Some(g));
        // Fields added later default.
        std::fs::write(&path, br#"{"size":[10.0,20.0]}"#).unwrap();
        assert_eq!(
            WindowGeometry::load(&path),
            Some(WindowGeometry::new(10.0, 20.0))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
