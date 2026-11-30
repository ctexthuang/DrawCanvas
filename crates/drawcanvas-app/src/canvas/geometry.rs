//! Pure canvas geometry: world/canvas transforms, zoom anchoring, hit testing
//! and resize math.
//!
//! Deliberately free of GPUI and of the core DTOs: the same math is unit-tested
//! here with the contract numbers (UI zoom 0.2–2.5, document zoom 0.05–10) and
//! is later reused by the GPUI view and by the app-layer command adapters.
//!
//! Coordinates: canvas coordinates are logical points relative to the canvas
//! surface's top-left corner (window offset is *not* baked in); world
//! coordinates are the document's own coordinates. The transform is
//! `canvas = world * zoom + pan`, matching the stage-2 spike (P5/P6).

/// UI-operable zoom range (UI contract §5 / core §4.8: widgets 0.2–2.5).
pub const UI_MIN_ZOOM: f32 = 0.2;
/// UI-operable zoom range (UI contract §5 / core §4.8: widgets 0.2–2.5).
pub const UI_MAX_ZOOM: f32 = 2.5;
/// Document-contract zoom range: reading accepts it and unedited values keep it.
pub const CONTRACT_MIN_ZOOM: f32 = 0.05;
/// Document-contract zoom range: reading accepts it and unedited values keep it.
pub const CONTRACT_MAX_ZOOM: f32 = 10.0;
/// Node sizes stay inside the document contract (core §4.4: 1–10000).
pub const NODE_MIN_SIZE: f32 = 1.0;
/// Node sizes stay inside the document contract (core §4.4: 1–10000).
pub const NODE_MAX_SIZE: f32 = 10_000.0;
/// Node coordinates stay inside the document contract (core §4.4: ≤1e7).
pub const NODE_COORD_LIMIT: f32 = 10_000_000.0;

/// A point in either coordinate space; the caller keeps track of which.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[must_use]
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    #[must_use]
    pub fn distance_to(self, other: Self) -> f32 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }
}

impl std::ops::Add for Point {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl std::ops::Sub for Point {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl std::ops::Mul<f32> for Point {
    type Output = Self;

    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs)
    }
}

/// Width/height pair, kept separate from [`Point`] so sizes cannot be added to
/// positions by accident.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

impl Size {
    pub const fn new(w: f32, h: f32) -> Self {
        Self { w, h }
    }
}

/// An axis-aligned rectangle: `x`/`y` is the top-left corner.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[must_use]
    pub fn left(self) -> f32 {
        self.x
    }

    #[must_use]
    pub fn right(self) -> f32 {
        self.x + self.w
    }

    #[must_use]
    pub fn top(self) -> f32 {
        self.y
    }

    #[must_use]
    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    #[must_use]
    pub fn center(self) -> Point {
        Point::new(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    #[must_use]
    pub fn contains(self, p: Point) -> bool {
        p.x >= self.left() && p.x <= self.right() && p.y >= self.top() && p.y <= self.bottom()
    }

    #[must_use]
    pub fn translated(self, delta: Point) -> Self {
        Self::new(self.x + delta.x, self.y + delta.y, self.w, self.h)
    }
}

/// Pan/origin offset plus zoom. `canvas = world * zoom + pan`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub pan: Point,
    pub zoom: f32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            pan: Point::ZERO,
            zoom: 1.0,
        }
    }
}

impl Viewport {
    #[must_use]
    pub fn new(pan: Point, zoom: f32) -> Self {
        Self { pan, zoom }
    }

    /// Converts a canvas point to world coordinates.
    #[must_use]
    pub fn canvas_to_world(self, canvas: Point) -> Point {
        Point::new(
            (canvas.x - self.pan.x) / self.zoom,
            (canvas.y - self.pan.y) / self.zoom,
        )
    }

    /// Converts a world point to canvas coordinates.
    #[must_use]
    pub fn world_to_canvas(self, world: Point) -> Point {
        Point::new(
            world.x * self.zoom + self.pan.x,
            world.y * self.zoom + self.pan.y,
        )
    }

    /// Zooms to `target_zoom` while keeping the world point under
    /// `anchor_canvas` fixed (stage-2 P6 behaviour), clamped to the UI range.
    #[must_use]
    pub fn zoom_at(self, anchor_canvas: Point, target_zoom: f32) -> Self {
        let zoom = clamp_ui_zoom(target_zoom);
        let world_under_anchor = self.canvas_to_world(anchor_canvas);
        let pan = Point::new(
            anchor_canvas.x - world_under_anchor.x * zoom,
            anchor_canvas.y - world_under_anchor.y * zoom,
        );
        Self { pan, zoom }
    }

    /// True when a zoom read from disk is inside the document contract; the UI
    /// shows such a value without rewriting it (core §4.8).
    ///
    /// Used when a document's viewport is loaded; that path arrives with the
    /// CoreApp adapter, so this is temporarily exempt from dead-code linting.
    #[allow(dead_code)]
    #[must_use]
    pub fn contract_zoom_accepted(zoom: f32) -> bool {
        zoom.is_finite() && (CONTRACT_MIN_ZOOM..=CONTRACT_MAX_ZOOM).contains(&zoom)
    }
}

/// Clamps a zoom to the UI-operable range (non-finite collapses to 1.0).
#[must_use]
pub fn clamp_ui_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() {
        zoom.clamp(UI_MIN_ZOOM, UI_MAX_ZOOM)
    } else {
        1.0
    }
}

/// Which edge/corner of a node box a pointer grabbed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHandle {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

impl ResizeHandle {
    pub const ALL: [Self; 8] = [
        Self::North,
        Self::South,
        Self::East,
        Self::West,
        Self::NorthEast,
        Self::NorthWest,
        Self::SouthEast,
        Self::SouthWest,
    ];

    #[must_use]
    pub fn touches_left(self) -> bool {
        matches!(self, Self::West | Self::NorthWest | Self::SouthWest)
    }

    #[must_use]
    pub fn touches_right(self) -> bool {
        matches!(self, Self::East | Self::NorthEast | Self::SouthEast)
    }

    #[must_use]
    pub fn touches_top(self) -> bool {
        matches!(self, Self::North | Self::NorthEast | Self::NorthWest)
    }

    #[must_use]
    pub fn touches_bottom(self) -> bool {
        matches!(self, Self::South | Self::SouthEast | Self::SouthWest)
    }

    /// The handle's position on the box, in the same space as `rect`.
    #[must_use]
    pub fn anchor(self, rect: Rect) -> Point {
        let x = if self.touches_left() {
            rect.left()
        } else if self.touches_right() {
            rect.right()
        } else {
            rect.center().x
        };
        let y = if self.touches_top() {
            rect.top()
        } else if self.touches_bottom() {
            rect.bottom()
        } else {
            rect.center().y
        };
        Point::new(x, y)
    }
}

/// Finds the resize handle under `point` (canvas space) for a box drawn in
/// canvas space, within `radius` canvas points. Returns the nearest handle.
pub fn handle_at(rect_canvas: Rect, point_canvas: Point, radius: f32) -> Option<ResizeHandle> {
    let mut best: Option<(f32, ResizeHandle)> = None;
    for handle in ResizeHandle::ALL {
        let distance = handle.anchor(rect_canvas).distance_to(point_canvas);
        if distance <= radius && best.is_none_or(|(best_distance, _)| distance < best_distance) {
            best = Some((distance, handle));
        }
    }
    best.map(|(_, handle)| handle)
}

/// Applies a world-space drag delta to a resize handle.
///
/// Only axes the handle actually touches are moved and clamped: an east drag
/// keeps the document's height even when it is below the UI minimum (contract
/// values outside the widget range must not be rewritten, core §4.8). The
/// opposite edge stays fixed while clamping.
#[must_use]
pub fn resize_rect(origin: Rect, handle: ResizeHandle, world_delta: Point, min_size: Size) -> Rect {
    let mut left = origin.left();
    let mut right = origin.right();
    let mut top = origin.top();
    let mut bottom = origin.bottom();
    let min_w = min_size.w;
    let min_h = min_size.h;

    if handle.touches_left() {
        left = origin.left() + world_delta.x;
        if right - left < min_w {
            left = right - min_w;
        }
    }
    if handle.touches_right() {
        right = origin.right() + world_delta.x;
        if right - left < min_w {
            right = left + min_w;
        }
    }
    if handle.touches_top() {
        top = origin.top() + world_delta.y;
        if bottom - top < min_h {
            top = bottom - min_h;
        }
    }
    if handle.touches_bottom() {
        bottom = origin.bottom() + world_delta.y;
        if bottom - top < min_h {
            bottom = top + min_h;
        }
    }

    Rect::new(left, top, right - left, bottom - top)
}

/// True when the point can be used as a pointer/origin coordinate.
#[must_use]
pub fn is_finite_point(point: Point) -> bool {
    point.is_finite()
}

/// True when a box can be written back as a node's geometry: finite origin
/// inside the contract coordinate bound and a size inside 1–10000.
///
/// This is stricter than [`is_valid_rect`]: a generic drawing rect may be
/// empty (width/height 0), a node may not (U-R5-a).
#[must_use]
pub fn is_valid_node_rect(rect: Rect) -> bool {
    rect.x.is_finite()
        && rect.y.is_finite()
        && rect.x.abs() <= NODE_COORD_LIMIT
        && rect.y.abs() <= NODE_COORD_LIMIT
        && rect.w.is_finite()
        && rect.h.is_finite()
        && (NODE_MIN_SIZE..=NODE_MAX_SIZE).contains(&rect.w)
        && (NODE_MIN_SIZE..=NODE_MAX_SIZE).contains(&rect.h)
}

/// True when a minimum size can be used for resizing: both axes inside the
/// node contract, so a resize can never produce an out-of-contract node.
#[must_use]
pub fn is_valid_node_min_size(size: Size) -> bool {
    size.w.is_finite()
        && size.h.is_finite()
        && (NODE_MIN_SIZE..=NODE_MAX_SIZE).contains(&size.w)
        && (NODE_MIN_SIZE..=NODE_MAX_SIZE).contains(&size.h)
}

/// True when the viewport can transform coordinates: finite pan, finite and
/// positive zoom (a zero zoom would divide by zero).
#[must_use]
pub fn is_valid_viewport(viewport: Viewport) -> bool {
    viewport.pan.is_finite() && viewport.zoom.is_finite() && viewport.zoom > 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < 1e-3,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn canvas_world_roundtrip_preserves_points() {
        let viewport = Viewport::new(Point::new(80.0, 70.0), 1.57);
        for world in [
            Point::new(0.0, 0.0),
            Point::new(120.0, 90.0),
            Point::new(-300.0, 45.5),
        ] {
            let back = viewport.canvas_to_world(viewport.world_to_canvas(world));
            assert_close(back.x, world.x);
            assert_close(back.y, world.y);
        }
    }

    #[test]
    fn zoom_keeps_world_point_under_anchor() {
        let viewport = Viewport::new(Point::new(80.0, 70.0), 1.0);
        let anchor = Point::new(280.0, 328.0);
        let world_before = viewport.canvas_to_world(anchor);

        let zoomed = viewport.zoom_at(anchor, 1.57);
        let world_after = zoomed.canvas_to_world(anchor);

        assert_close(world_after.x, world_before.x);
        assert_close(world_after.y, world_before.y);
        assert_close(zoomed.zoom, 1.57);
    }

    #[test]
    fn zoom_clamps_to_ui_range_and_rejects_non_finite() {
        let viewport = Viewport::default();
        assert_close(viewport.zoom_at(Point::ZERO, 0.01).zoom, UI_MIN_ZOOM);
        assert_close(viewport.zoom_at(Point::ZERO, 99.0).zoom, UI_MAX_ZOOM);
        assert_close(clamp_ui_zoom(f32::NAN), 1.0);
        assert_close(clamp_ui_zoom(f32::INFINITY), 1.0);
    }

    #[test]
    fn contract_zoom_accepts_document_range_only() {
        assert!(Viewport::contract_zoom_accepted(CONTRACT_MIN_ZOOM));
        assert!(Viewport::contract_zoom_accepted(CONTRACT_MAX_ZOOM));
        assert!(Viewport::contract_zoom_accepted(8.0));
        assert!(!Viewport::contract_zoom_accepted(0.04));
        assert!(!Viewport::contract_zoom_accepted(10.5));
        assert!(!Viewport::contract_zoom_accepted(f32::NAN));
    }

    #[test]
    fn handle_hit_test_prefers_nearest_and_respects_radius() {
        let rect = Rect::new(100.0, 100.0, 200.0, 100.0);
        assert_eq!(
            handle_at(rect, Point::new(100.0, 100.0), 6.0),
            Some(ResizeHandle::NorthWest)
        );
        assert_eq!(
            handle_at(rect, Point::new(300.0, 150.0), 6.0),
            Some(ResizeHandle::East)
        );
        assert_eq!(handle_at(rect, rect.center(), 6.0), None);
        assert_eq!(handle_at(rect, Point::new(94.0, 100.0), 3.0), None);
    }

    #[test]
    fn resize_south_east_grows_and_keeps_origin() {
        let origin = Rect::new(100.0, 100.0, 200.0, 100.0);
        let resized = resize_rect(
            origin,
            ResizeHandle::SouthEast,
            Point::new(30.0, 20.0),
            Size::new(1.0, 1.0),
        );
        assert_close(resized.left(), 100.0);
        assert_close(resized.top(), 100.0);
        assert_close(resized.w, 230.0);
        assert_close(resized.h, 120.0);
    }

    #[test]
    fn east_drag_keeps_untouched_height_below_minimum() {
        // Height 10 is inside the document contract but below the UI minimum;
        // an east drag must not rewrite it (U-R2).
        let origin = Rect::new(100.0, 100.0, 200.0, 10.0);
        let resized = resize_rect(
            origin,
            ResizeHandle::East,
            Point::new(30.0, 999.0),
            Size::new(40.0, 40.0),
        );
        assert_close(resized.h, 10.0);
        assert_close(resized.top(), 100.0);
        assert_close(resized.w, 230.0);
    }

    #[test]
    fn south_drag_keeps_untouched_width_below_minimum() {
        let origin = Rect::new(100.0, 100.0, 10.0, 200.0);
        let resized = resize_rect(
            origin,
            ResizeHandle::South,
            Point::new(999.0, 30.0),
            Size::new(40.0, 40.0),
        );
        assert_close(resized.w, 10.0);
        assert_close(resized.left(), 100.0);
        assert_close(resized.h, 230.0);
    }

    #[test]
    fn clamped_axis_keeps_opposite_edge_for_corner_handles() {
        let origin = Rect::new(100.0, 100.0, 200.0, 200.0);
        let resized = resize_rect(
            origin,
            ResizeHandle::NorthWest,
            Point::new(500.0, 500.0),
            Size::new(40.0, 30.0),
        );
        assert_close(resized.left(), 260.0);
        assert_close(resized.top(), 270.0);
        assert_close(resized.right(), 300.0);
        assert_close(resized.bottom(), 300.0);
    }

    #[test]
    fn node_geometry_distinguishes_empty_drawing_rects() {
        // Empty generic rect is fine for painting but not a node.
        let empty = Rect::new(10.0, 10.0, 0.0, 0.0);
        assert!(!is_valid_node_rect(empty));

        assert!(is_valid_node_rect(Rect::new(0.0, 0.0, 1.0, 10_000.0)));
        assert!(!is_valid_node_rect(Rect::new(0.0, 0.0, 0.5, 10.0)));
        assert!(!is_valid_node_rect(Rect::new(0.0, 0.0, 10_001.0, 10.0)));
        assert!(!is_valid_node_rect(Rect::new(
            NODE_COORD_LIMIT + 1.0,
            0.0,
            10.0,
            10.0
        )));
        assert!(is_valid_node_min_size(Size::new(1.0, 1.0)));
        assert!(!is_valid_node_min_size(Size::new(0.0, 1.0)));
        assert!(!is_valid_node_min_size(Size::new(1.0, 10_001.0)));
    }

    #[test]
    fn geometry_validators_reject_non_finite_and_zero_zoom() {
        assert!(is_valid_viewport(Viewport::new(Point::ZERO, 1.0)));
        assert!(!is_valid_viewport(Viewport::new(Point::ZERO, 0.0)));
        assert!(!is_valid_viewport(Viewport::new(Point::ZERO, f32::NAN)));
        assert!(!is_valid_viewport(Viewport::new(
            Point::new(f32::NAN, 0.0),
            1.0
        )));
        assert!(!is_valid_node_rect(Rect::new(f32::INFINITY, 0.0, 1.0, 1.0)));
        assert!(!is_valid_node_rect(Rect::new(0.0, 0.0, -1.0, 1.0)));
        assert!(!is_finite_point(Point::new(0.0, f32::NAN)));
    }

    #[test]
    fn resize_north_west_keeps_opposite_corner() {
        let origin = Rect::new(100.0, 100.0, 200.0, 100.0);
        let resized = resize_rect(
            origin,
            ResizeHandle::NorthWest,
            Point::new(20.0, 10.0),
            Size::new(1.0, 1.0),
        );
        assert_close(resized.right(), 300.0);
        assert_close(resized.bottom(), 200.0);
        assert_close(resized.left(), 120.0);
        assert_close(resized.top(), 110.0);
    }

    #[test]
    fn resize_clamps_to_min_size_without_moving_opposite_edge() {
        let origin = Rect::new(100.0, 100.0, 200.0, 100.0);
        let resized = resize_rect(
            origin,
            ResizeHandle::NorthWest,
            Point::new(500.0, 500.0),
            Size::new(40.0, 30.0),
        );
        assert_close(resized.w, 40.0);
        assert_close(resized.h, 30.0);
        assert_close(resized.right(), 300.0);
        assert_close(resized.bottom(), 200.0);
        assert_close(resized.left(), 260.0);
        assert_close(resized.top(), 170.0);
    }

    #[test]
    fn rect_contains_and_normalizes() {
        let rect = Rect::new(10.0, 10.0, 100.0, 50.0);
        assert!(rect.contains(Point::new(10.0, 10.0)));
        assert!(rect.contains(Point::new(110.0, 60.0)));
        assert!(!rect.contains(Point::new(111.0, 30.0)));
    }
}
