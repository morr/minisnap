//! The overlay selection session machine: the rules of selecting a region
//! on the frozen frame, free of AppKit.
//!
//! The view (`overlay.rs`) unpacks `NSEvent`s, pairs surfaces with screens
//! (`SurfaceMap`) and drives the HUD; this module decides what every event
//! means. The phases are `Idle` (cursor moving, target may switch) and
//! `Drag` (left button held, rectangle being drawn), with two orthogonal
//! axes: a click resolution in flight (`resolving` — down/up are swallowed
//! while the background answer is pending, but the cursor keeps feeding
//! the loupe and may still switch targets) and the mode being over
//! (`Dormant` — a finished or never-begun session refuses everything).
//!
//! All geometry runs through `capture::geometry`; the machine speaks
//! display-local points and target-frame pixels, never AppKit types.
#![allow(dead_code)]

use objc2_core_foundation::{CGPoint, CGRect, CGSize};

use crate::capture::geometry;

/// Movement tolerance (in points) within which down+up counts as a click.
pub(crate) const CLICK_TOLERANCE_PT: f64 = 3.0;

/// The data of the current capture target the machine's math needs; the
/// view fills it at every presentation (`apply_target`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TargetInfo {
    /// Target screen frame size in points (the overlay window's frame).
    pub(crate) display_size_pt: CGSize,
    /// Target display frame in ScreenCaptureKit global points.
    pub(crate) display_frame_sckit: CGRect,
    /// The frame's own pixel-per-point ratio (`capture::image_scale`).
    pub(crate) scale: f64,
    /// Full-image pixel size; `(0, 0)` means no frozen frame.
    pub(crate) image_size_px: (usize, usize),
}

/// What the session ended with. The frozen frame attaches to `Selected`
/// in the view (the machine already downgraded a `Selected` without a
/// frame to `Cancelled`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Outcome {
    /// A final selection: the pixel rect of the target frame's image
    /// (top-left origin).
    Selected { pixel_rect: CGRect },
    /// The mode was cancelled (Esc / veil click / screen change / a
    /// selection that lost its frame).
    Cancelled,
}

/// The interaction phase.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Phase {
    /// The mode is not live: before `begin` or after a finish. Every
    /// event is refused here.
    Dormant,
    /// Moving the cursor, no button held.
    Idle,
    /// Left button held: the selection rectangle is being drawn from
    /// `start` (display-local points).
    Drag { start: CGPoint },
}

/// The answer of one fed mouse-down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum DownEffect {
    /// The event is swallowed: the mode is over, or a click resolution is
    /// in flight (the overlay is about to close).
    Ignored,
    /// A drag starts at the point.
    StartDrag,
}

/// The live preview of an in-progress drag, for the HUD.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DragPreview {
    /// The selection rectangle in display-local points (the dim strips).
    pub(crate) rect: CGRect,
    /// The selection size in logical pixels (the size readout, like the
    /// loupe).
    pub(crate) readout: (f64, f64),
    /// The cursor clamped into the display bounds.
    pub(crate) point: CGPoint,
}

/// The answer of one fed mouse-up.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum UpEffect {
    /// The event is swallowed.
    Ignored,
    /// The mode finishes with the outcome (a drag past the click
    /// tolerance, or a click without a frozen frame).
    Finish(Outcome),
    /// A click: resolve the topmost window under the cursor in the
    /// background; the view spawns the resolver, then reports back via
    /// `resolution_started`/`resolution_poll`.
    ResolveClick { point_sckit: CGPoint },
}

/// One poll result of the resolver channel, as the view read it from its
/// `Receiver`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Resolution {
    /// The resolver answered with a pixel rect.
    Arrived(CGRect),
    /// The answer has not arrived yet; the mode stays on screen.
    Pending,
    /// The channel is closed (the resolver died): the wait is over,
    /// nothing is selected.
    ChannelClosed,
}

/// What `finish` was asked to do; the no-frame downgrade happens inside.
#[derive(Debug, Clone, Copy)]
enum FinishRequest {
    Selected { pixel_rect: CGRect },
    Cancelled,
}

/// The rules of one overlay selection session. The view holds one for
/// the whole process; `begin`/`retarget` walk it between sessions and
/// targets.
pub(crate) struct SelectionSession {
    phase: Phase,
    /// A click resolution is in flight: down/up are swallowed until the
    /// answer arrives, is cancelled with the mode, or the channel dies.
    resolving: bool,
    /// Index into the session's surfaces of the current capture target.
    target: usize,
    /// The current target's data the math needs.
    info: TargetInfo,
}

impl SelectionSession {
    /// A dormant session (no overlay mode).
    pub(crate) fn new() -> Self {
        SelectionSession {
            phase: Phase::Dormant,
            resolving: false,
            target: 0,
            info: TargetInfo {
                display_size_pt: CGSize::new(0.0, 0.0),
                display_frame_sckit: CGRect::ZERO,
                scale: 1.0,
                image_size_px: (0, 0),
            },
        }
    }

    /// Whether the overlay mode is live (between `begin` and a finish).
    pub(crate) fn is_active(&self) -> bool {
        self.phase != Phase::Dormant
    }

    /// The current capture target index (into the session's surfaces).
    pub(crate) fn target(&self) -> usize {
        self.target
    }

    /// Enter the mode (the entry of `show`): idle, no pending resolution.
    /// The view refuses a re-entrant show before calling this.
    pub(crate) fn begin(&mut self) {
        self.phase = Phase::Idle;
        self.resolving = false;
    }

    /// The presentation switched to target `index` (the shared path of
    /// `show` and a cursor-driven switch): reset to the idle phase and
    /// adopt the target's data. An in-flight click resolution deliberately
    /// rides over — its answer finishes the mode with the rect it resolved
    /// and the new target's frame data.
    pub(crate) fn retarget(&mut self, target: usize, info: TargetInfo) {
        self.phase = Phase::Idle;
        self.target = target;
        self.info = info;
    }

    /// The gate of cursor scanning (`mouseMoved`): the loupe, the target
    /// switch lookup and the coordinate readout live only in the idle
    /// phase — and keep working while a click resolution is in flight.
    pub(crate) fn pointer_scan_ready(&self) -> bool {
        self.phase == Phase::Idle
    }

    /// Cursor moved in the idle phase: the point clamped into the display
    /// bounds for the HUD; `None` outside the gate (mode over, or a drag
    /// in progress — the drag speaks through `cursor_dragged`).
    pub(crate) fn cursor_moved(&mut self, raw: CGPoint) -> Option<CGPoint> {
        if self.phase != Phase::Idle {
            return None;
        }
        Some(geometry::clamp_point(
            raw,
            CGRect::new(CGPoint::ZERO, self.info.display_size_pt),
        ))
    }

    /// Whether switching the capture target to surface `index` is
    /// allowed: the mode is live and the index is not the current target.
    /// Whether the surface has a live screen behind it is the view's
    /// knowledge (`SurfaceMap`), checked after this guard.
    pub(crate) fn switch_allowed(&self, index: usize) -> bool {
        self.phase != Phase::Dormant && index != self.target
    }

    /// Left button down: arms a drag at the point — unless the mode is
    /// over or a click resolution is in flight (the overlay is about to
    /// close).
    pub(crate) fn cursor_down(&mut self, point: CGPoint) -> DownEffect {
        if self.phase == Phase::Dormant || self.resolving {
            return DownEffect::Ignored;
        }
        self.phase = Phase::Drag { start: point };
        DownEffect::StartDrag
    }

    /// Drag progress: the clamped rectangle for the dim strips, the size
    /// readout in logical pixels; `None` when no drag is in progress.
    pub(crate) fn cursor_dragged(&mut self, raw: CGPoint) -> Option<DragPreview> {
        let Phase::Drag { start } = self.phase else {
            return None;
        };
        let point = geometry::clamp_point(
            raw,
            CGRect::new(CGPoint::ZERO, self.info.display_size_pt),
        );
        let rect = CGRect::new(
            CGPoint::new(start.x.min(point.x), start.y.min(point.y)),
            CGSize::new((point.x - start.x).abs(), (point.y - start.y).abs()),
        );
        let pixel_rect = geometry::selection_to_pixel_rect(
            rect,
            self.info.display_size_pt,
            self.info.scale,
        );
        // The HUD speaks logical pixels, like the loupe.
        let factor = self.info.scale.round().max(1.0);
        Some(DragPreview {
            rect,
            readout: (
                pixel_rect.size.width / factor,
                pixel_rect.size.height / factor,
            ),
            point,
        })
    }

    /// Left button up: a drag past the click tolerance finishes the mode
    /// with the selection; within the tolerance it is a click — resolved
    /// against the T0 windows in the background (`ResolveClick`), or, with
    /// no frozen frame at all, finished as cancelled right away (the
    /// no-frame downgrade).
    pub(crate) fn cursor_up(&mut self, raw: CGPoint) -> UpEffect {
        if self.resolving {
            return UpEffect::Ignored;
        }
        let Phase::Drag { start } = self.phase else {
            return UpEffect::Ignored;
        };
        self.phase = Phase::Idle;
        let moved = (raw.x - start.x).abs() > CLICK_TOLERANCE_PT
            || (raw.y - start.y).abs() > CLICK_TOLERANCE_PT;
        if moved {
            // Drag: normalize the selection and crop in pixel space.
            let rect = geometry::intersect(
                CGRect::new(
                    CGPoint::new(start.x.min(raw.x), start.y.min(raw.y)),
                    CGSize::new((raw.x - start.x).abs(), (raw.y - start.y).abs()),
                ),
                CGRect::new(CGPoint::ZERO, self.info.display_size_pt),
            );
            let pixel_rect = geometry::selection_to_pixel_rect(
                rect,
                self.info.display_size_pt,
                self.info.scale,
            );
            return UpEffect::Finish(
                self.finish(FinishRequest::Selected { pixel_rect })
                    .expect("a live session finishes"),
            );
        }
        // Click: the topmost T0 window under the cursor; a miss (empty
        // desktop area) takes the whole display. Without a frozen frame
        // there is nothing to resolve against — the mode ends cancelled.
        if self.info.image_size_px == (0, 0) {
            return UpEffect::Finish(
                self.finish(FinishRequest::Cancelled)
                    .expect("a live session finishes"),
            );
        }
        UpEffect::ResolveClick {
            point_sckit: geometry::display_point_to_sckit(
                raw,
                self.info.display_size_pt.height,
                self.info.display_frame_sckit,
            ),
        }
    }

    /// The view spawned the background resolver: mark the wait. Until the
    /// answer, mouse down/up are swallowed; Esc and the other cancel
    /// paths still finish the mode.
    pub(crate) fn resolution_started(&mut self) {
        self.resolving = true;
    }

    /// Feed one poll of the resolver channel: `Arrived` finishes the mode
    /// with the rect, `Pending` keeps waiting, `ChannelClosed` drops the
    /// wait without an outcome. `Some` — the mode finished, the view
    /// tears down and delivers the outcome.
    pub(crate) fn resolution_poll(&mut self, resolution: Resolution) -> Option<Outcome> {
        match resolution {
            Resolution::Pending => None,
            Resolution::Arrived(pixel_rect) => {
                self.resolving = false;
                self.finish(FinishRequest::Selected { pixel_rect })
            }
            Resolution::ChannelClosed => {
                self.resolving = false;
                None
            }
        }
    }

    /// Cancel the mode (Esc, a veil click, a display configuration
    /// change). `None` when there is nothing to cancel.
    pub(crate) fn cancel(&mut self) -> Option<Outcome> {
        self.finish(FinishRequest::Cancelled)
    }

    /// Finish as a selection of the rect in captured-frame pixels
    /// (top-left origin). Clamps into the frame; an empty result is an
    /// error rather than a silent no-op.
    pub(crate) fn agent_select(
        &mut self,
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    ) -> Result<Option<Outcome>, String> {
        if self.phase == Phase::Dormant {
            return Err("overlay: the capture mode is not active".into());
        }
        let (image_w, image_h) = self.info.image_size_px;
        let rect = geometry::intersect(
            CGRect::new(CGPoint::new(x, y), CGSize::new(w, h)),
            CGRect::new(
                CGPoint::ZERO,
                CGSize::new(image_w as f64, image_h as f64),
            ),
        );
        if rect == CGRect::ZERO {
            return Err(format!(
                "overlay: empty selection rect ({x},{y},{w},{h}) in a {image_w}x{image_h} frame"
            ));
        }
        Ok(self.finish(FinishRequest::Selected { pixel_rect: rect }))
    }

    /// Complete the mode: over, resolution dropped, outcome decided. A
    /// `Selected` without a frozen frame downgrades to a cancellation
    /// (should never happen). Idempotent: an over mode yields `None`.
    fn finish(&mut self, request: FinishRequest) -> Option<Outcome> {
        if self.phase == Phase::Dormant {
            return None;
        }
        self.phase = Phase::Dormant;
        self.resolving = false;
        let pixel_rect = match request {
            FinishRequest::Selected { pixel_rect } => pixel_rect,
            FinishRequest::Cancelled => return Some(Outcome::Cancelled),
        };
        if self.info.image_size_px == (0, 0) {
            return Some(Outcome::Cancelled);
        }
        Some(Outcome::Selected { pixel_rect })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 1440x900 display at SCKit (0, 1080), 2x, with a frame.
    fn info_a() -> TargetInfo {
        TargetInfo {
            display_size_pt: CGSize::new(1440.0, 900.0),
            display_frame_sckit: CGRect::new(CGPoint::new(0.0, 1080.0), CGSize::new(1440.0, 900.0)),
            scale: 2.0,
            image_size_px: (2880, 1800),
        }
    }

    /// A 1920x1080 display at the SCKit origin, 1x, with a frame.
    fn info_b() -> TargetInfo {
        TargetInfo {
            display_size_pt: CGSize::new(1920.0, 1080.0),
            display_frame_sckit: CGRect::ZERO,
            scale: 1.0,
            image_size_px: (1920, 1080),
        }
    }

    fn pt(x: f64, y: f64) -> CGPoint {
        CGPoint::new(x, y)
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
        CGRect::new(CGPoint::new(x, y), CGSize::new(w, h))
    }

    fn selected_rect(effect: UpEffect) -> CGRect {
        let UpEffect::Finish(Outcome::Selected { pixel_rect }) = effect else {
            panic!("expected Finish(Selected), got {effect:?}");
        };
        pixel_rect
    }

    #[test]
    fn dormant_session_refuses_everything() {
        let mut s = SelectionSession::new();
        assert!(!s.is_active());
        assert!(!s.pointer_scan_ready());
        assert_eq!(s.cursor_moved(pt(10.0, 10.0)), None);
        assert_eq!(s.cursor_down(pt(10.0, 10.0)), DownEffect::Ignored);
        assert_eq!(s.cursor_dragged(pt(10.0, 10.0)), None);
        assert_eq!(s.cursor_up(pt(10.0, 10.0)), UpEffect::Ignored);
        assert!(!s.switch_allowed(0));
        assert_eq!(s.cancel(), None);
        assert!(s.agent_select(0.0, 0.0, 10.0, 10.0).is_err());
    }

    #[test]
    fn begin_enters_the_idle_phase() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        assert!(s.is_active());
        assert!(s.pointer_scan_ready());
        assert_eq!(s.target(), 0);
    }

    #[test]
    fn cursor_moved_clamps_into_the_display() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        assert_eq!(s.cursor_moved(pt(1500.0, 400.0)), Some(pt(1440.0, 400.0)));
        assert_eq!(s.cursor_moved(pt(-5.0, -1.0)), Some(pt(0.0, 0.0)));
        assert_eq!(s.cursor_moved(pt(100.0, 450.0)), Some(pt(100.0, 450.0)));
    }

    #[test]
    fn cursor_moved_refused_outside_the_idle_phase() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        assert_eq!(s.cursor_down(pt(100.0, 100.0)), DownEffect::StartDrag);
        // A drag speaks through cursor_dragged, not cursor_moved.
        assert_eq!(s.cursor_moved(pt(150.0, 150.0)), None);
        // After the mode is over, nothing scans either.
        assert_eq!(s.cancel(), Some(Outcome::Cancelled));
        assert_eq!(s.cursor_moved(pt(150.0, 150.0)), None);
    }

    #[test]
    fn down_starts_a_drag() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        assert_eq!(s.cursor_down(pt(100.0, 100.0)), DownEffect::StartDrag);
        assert!(!s.pointer_scan_ready());
    }

    #[test]
    fn drag_preview_clamps_and_maps_pixels() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(100.0, 100.0));
        let preview = s.cursor_dragged(pt(600.0, 500.0)).expect("preview");
        assert_eq!(preview.rect, rect(100.0, 100.0, 500.0, 400.0));
        assert_eq!(preview.point, pt(600.0, 500.0));
        // Pixel rect of (100,100,500,400) at 2x on a 1440x900 frame:
        // x in [200, 1200], y in [(900-500)*2, (900-100)*2] = [800, 1600].
        assert_eq!(selected_rect_for_preview(&preview), rect(200.0, 800.0, 1000.0, 800.0));
        // The HUD readout speaks logical pixels (pixel size / factor 2).
        assert_eq!(preview.readout, (500.0, 400.0));
        // Past the edges the cursor clamps and the rect follows.
        let preview = s.cursor_dragged(pt(-50.0, 1200.0)).expect("preview");
        assert_eq!(preview.point, pt(0.0, 900.0));
        assert_eq!(preview.rect, rect(0.0, 100.0, 100.0, 800.0));
    }

    /// The pixel rect behind a preview, the way the machine computes it.
    fn selected_rect_for_preview(preview: &DragPreview) -> CGRect {
        geometry::selection_to_pixel_rect(
            preview.rect,
            CGSize::new(1440.0, 900.0),
            2.0,
        )
    }

    #[test]
    fn dragged_without_a_drag_is_none() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        assert_eq!(s.cursor_dragged(pt(10.0, 10.0)), None);
    }

    #[test]
    fn up_within_tolerance_is_a_click_resolved_in_sckit_points() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(500.0, 500.0));
        // |dx| = 2pt, within the 3pt tolerance: a click.
        let UpEffect::ResolveClick { point_sckit } = s.cursor_up(pt(502.0, 500.0)) else {
            panic!("expected ResolveClick");
        };
        // Display-local (502, 500) on a 900pt display at SCKit (0, 1080):
        // x stays, y flips and takes the display origin.
        assert_eq!((point_sckit.x, point_sckit.y), (502.0, 1480.0));
        // The view spawns the resolver and reports the wait; from then on
        // down/up are swallowed until the answer.
        s.resolution_started();
        assert_eq!(s.cursor_down(pt(10.0, 10.0)), DownEffect::Ignored);
        assert_eq!(s.cursor_up(pt(10.0, 10.0)), UpEffect::Ignored);
    }

    #[test]
    fn up_at_the_exact_tolerance_is_still_a_click() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_b());
        s.cursor_down(pt(500.0, 500.0));
        let effect = s.cursor_up(pt(503.0, 500.0));
        assert!(matches!(effect, UpEffect::ResolveClick { .. }));
    }

    #[test]
    fn up_beyond_tolerance_finishes_with_the_pixel_rect() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(100.0, 100.0));
        let pixel_rect = selected_rect(s.cursor_up(pt(204.0, 300.0)));
        assert_eq!(pixel_rect, rect(200.0, 1200.0, 208.0, 400.0));
        assert!(!s.is_active());
    }

    #[test]
    fn click_without_a_frame_finishes_cancelled() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, TargetInfo { image_size_px: (0, 0), ..info_a() });
        s.cursor_down(pt(500.0, 500.0));
        assert_eq!(
            s.cursor_up(pt(500.0, 500.0)),
            UpEffect::Finish(Outcome::Cancelled)
        );
    }

    #[test]
    fn up_out_of_a_drag_is_ignored() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        // No drag in progress: the up is swallowed.
        assert_eq!(s.cursor_up(pt(500.0, 500.0)), UpEffect::Ignored);
        assert!(s.is_active());
    }

    #[test]
    fn moved_during_a_resolution_keeps_feeding_the_loupe() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(500.0, 500.0));
        assert!(matches!(s.cursor_up(pt(500.0, 500.0)), UpEffect::ResolveClick { .. }));
        s.resolution_started();
        // The scan gate stays open and the cursor keeps clamping.
        assert!(s.pointer_scan_ready());
        assert_eq!(s.cursor_moved(pt(100.0, 100.0)), Some(pt(100.0, 100.0)));
    }

    #[test]
    fn resolution_arrived_finishes_selected() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(500.0, 500.0));
        assert!(matches!(s.cursor_up(pt(500.0, 500.0)), UpEffect::ResolveClick { .. }));
        s.resolution_started();
        assert_eq!(
            s.resolution_poll(Resolution::Arrived(rect(10.0, 20.0, 300.0, 200.0))),
            Some(Outcome::Selected {
                pixel_rect: rect(10.0, 20.0, 300.0, 200.0)
            })
        );
        assert!(!s.is_active());
    }

    #[test]
    fn resolution_pending_keeps_the_mode_and_the_swallow() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(500.0, 500.0));
        assert!(matches!(s.cursor_up(pt(500.0, 500.0)), UpEffect::ResolveClick { .. }));
        s.resolution_started();
        assert_eq!(s.resolution_poll(Resolution::Pending), None);
        assert!(s.is_active());
        assert_eq!(s.cursor_down(pt(10.0, 10.0)), DownEffect::Ignored);
        assert_eq!(s.cursor_up(pt(10.0, 10.0)), UpEffect::Ignored);
    }

    #[test]
    fn resolution_channel_closed_drops_the_wait() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(500.0, 500.0));
        assert!(matches!(s.cursor_up(pt(500.0, 500.0)), UpEffect::ResolveClick { .. }));
        s.resolution_started();
        assert_eq!(s.resolution_poll(Resolution::ChannelClosed), None);
        // The wait is over without an outcome; the session is usable again.
        assert!(s.is_active());
        assert_eq!(s.cursor_down(pt(10.0, 10.0)), DownEffect::StartDrag);
    }

    #[test]
    fn resolution_after_a_target_switch_finishes_with_the_click_rect() {
        // Pins the current behavior: the click resolved on target A, the
        // cursor moved to target B, the answer finishes the mode with A's
        // rect and B's frame data already in place.
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(500.0, 500.0));
        assert!(matches!(s.cursor_up(pt(500.0, 500.0)), UpEffect::ResolveClick { .. }));
        s.resolution_started();
        s.retarget(1, info_b());
        assert_eq!(s.target(), 1);
        assert_eq!(
            s.resolution_poll(Resolution::Arrived(rect(10.0, 20.0, 300.0, 200.0))),
            Some(Outcome::Selected {
                pixel_rect: rect(10.0, 20.0, 300.0, 200.0)
            })
        );
    }

    #[test]
    fn esc_cancels_from_a_drag() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(100.0, 100.0));
        assert_eq!(s.cancel(), Some(Outcome::Cancelled));
        assert!(!s.is_active());
    }

    #[test]
    fn esc_cancels_while_a_resolution_is_in_flight() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(500.0, 500.0));
        assert!(matches!(s.cursor_up(pt(500.0, 500.0)), UpEffect::ResolveClick { .. }));
        s.resolution_started();
        assert_eq!(s.cancel(), Some(Outcome::Cancelled));
        // A new session starts clean: no stale resolution swallows it.
        s.begin();
        s.retarget(0, info_a());
        assert_eq!(s.cursor_down(pt(10.0, 10.0)), DownEffect::StartDrag);
    }

    #[test]
    fn finishing_is_idempotent() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(100.0, 100.0));
        let _ = selected_rect(s.cursor_up(pt(300.0, 300.0)));
        assert!(!s.is_active());
        assert_eq!(s.cancel(), None);
        assert!(s.agent_select(0.0, 0.0, 10.0, 10.0).is_err());
        assert_eq!(s.cursor_down(pt(10.0, 10.0)), DownEffect::Ignored);
    }

    #[test]
    fn agent_select_clamps_into_the_frame_and_finishes() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        // Clamped into the 2880x1800 frame from (-100,-100).
        assert_eq!(
            s.agent_select(-100.0, -100.0, 200.0, 200.0),
            Ok(Some(Outcome::Selected {
                pixel_rect: rect(0.0, 0.0, 100.0, 100.0)
            }))
        );
        assert!(!s.is_active());
    }

    #[test]
    fn agent_select_errors_on_an_empty_result() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, TargetInfo { image_size_px: (100, 100), ..info_a() });
        let err = s
            .agent_select(150.0, 150.0, 10.0, 10.0)
            .expect_err("empty rect");
        assert!(err.contains("empty selection rect"));
        // The refused request leaves the session alive.
        assert!(s.is_active());
    }

    #[test]
    fn agent_select_refused_when_dormant() {
        let mut s = SelectionSession::new();
        let err = s.agent_select(0.0, 0.0, 10.0, 10.0).expect_err("dormant");
        assert!(err.contains("not active"));
    }

    #[test]
    fn a_stray_down_re_arms_the_drag_start() {
        // The current handler re-arms on a second down without an up; the
        // machine keeps the rule.
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(100.0, 100.0));
        assert_eq!(s.cursor_down(pt(200.0, 200.0)), DownEffect::StartDrag);
        let preview = s.cursor_dragged(pt(300.0, 300.0)).expect("preview");
        assert_eq!(preview.rect, rect(200.0, 200.0, 100.0, 100.0));
    }

    #[test]
    fn retarget_resets_a_drag_to_idle() {
        // An interrupted drag followed by a presentation reset: the next
        // up without a drag is swallowed, the scan gate is back.
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        s.cursor_down(pt(100.0, 100.0));
        s.retarget(1, info_b());
        assert!(s.pointer_scan_ready());
        assert_eq!(s.cursor_up(pt(400.0, 400.0)), UpEffect::Ignored);
        assert_eq!(s.cursor_dragged(pt(400.0, 400.0)), None);
    }

    #[test]
    fn switch_allowed_excludes_the_current_target_and_dormant() {
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(0, info_a());
        assert!(s.switch_allowed(1));
        assert!(s.switch_allowed(2));
        assert!(!s.switch_allowed(0));
        s.cancel();
        assert!(!s.switch_allowed(1));
    }

    #[test]
    fn a_resolution_can_start_on_drag_target_data() {
        // Sanity on the resolve point: the click point is translated
        // through the *current* target's SCKit frame at up time.
        let mut s = SelectionSession::new();
        s.begin();
        s.retarget(1, info_b());
        s.cursor_down(pt(100.0, 200.0));
        let UpEffect::ResolveClick { point_sckit } = s.cursor_up(pt(100.0, 200.0)) else {
            panic!("expected ResolveClick");
        };
        // Target B sits at the SCKit origin: y flips around its height.
        assert_eq!((point_sckit.x, point_sckit.y), (100.0, 880.0));
    }
}
