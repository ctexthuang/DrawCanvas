//! Canvas view structure and interaction state machine.
//!
//! Owns what the view needs while the pointer is down (drag session, preview
//! geometry, selection/hover), and produces exactly one [`CanvasIntent`] when
//! the gesture ends. The caller turns that intent into one core
//! `apply_graph_operation` call — the view never mutates the document itself.
//!
//! Returned intents follow the frozen mapping (stage3-review §8.2):
//! north/west handles change `x`/`y` too, so they map to a single strong-typed
//! `update_node` geometry patch; east/south only change the size and map to
//! `resize_node`. Untouched fields are never rewritten.
//!
//! No GPUI types here: the state machine is testable head-less and is wired to
//! the GPUI element in the next batch.

use super::geometry::{
    Point, Rect, ResizeHandle, Size, Viewport, handle_at, is_finite_point, is_valid_node_min_size,
    is_valid_node_rect, is_valid_viewport, resize_rect,
};

/// A press becomes a drag after the pointer moved this many **canvas** points,
/// independent of zoom (U-R4).
pub const DRAG_THRESHOLD: f32 = 2.0;

/// Rejected input for a gesture entry point (U-R5: refuse, keep state, no intent).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasInputError {
    NonFinitePointer,
    InvalidViewport,
    /// The press point is finite, but pan/zoom turns it into a non-finite world
    /// coordinate (e.g. `f32::MAX` at zoom 0.2) — U-R5-a.
    TransformOverflow,
    /// The box cannot be a node: empty/negative or outside 1–10000.
    InvalidRect,
    InvalidMinSize,
    InvalidHandleRadius,
}

/// Active canvas tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Select,
    /// The hand tool returns with the UI-R1 floating toolbar.
    #[allow(dead_code)]
    Pan,
}

/// What the pointer is currently doing.
#[derive(Debug, Clone, PartialEq)]
pub enum DragSession {
    None,
    Panning {
        press_canvas: Point,
        last_canvas: Point,
        start_pan: Point,
        moved: bool,
    },
    Moving {
        node: String,
        press_canvas: Point,
        grab_world: Point,
        origin: Rect,
        preview: Rect,
        moved: bool,
    },
    /// Atomic group move frozen at press time: every selected node keeps its
    /// original world box and the same world delta is applied to all of them.
    MovingGroup {
        nodes: Vec<(String, Rect)>,
        press_canvas: Point,
        grab_world: Point,
        previews: Vec<Rect>,
        moved: bool,
    },
    Resizing {
        node: String,
        handle: ResizeHandle,
        press_canvas: Point,
        grab_world: Point,
        origin: Rect,
        min_size: Size,
        preview: Rect,
        moved: bool,
    },
    Connecting {
        from: String,
        origin_world: Point,
        pointer_world: Point,
        target: Option<String>,
    },
}

impl DragSession {
    #[must_use]
    pub fn is_active(&self) -> bool {
        !matches!(self, Self::None)
    }

    /// Preview box for the moved/resized node, if any (used for painting).
    pub fn preview_rect(&self) -> Option<Rect> {
        match self {
            Self::Moving { preview, .. } | Self::Resizing { preview, .. } => Some(*preview),
            _ => None,
        }
    }

    /// Every preview box of the active gesture (one for a single move/resize,
    /// one per node for a frozen group move).
    #[must_use]
    pub fn preview_rects(&self) -> Vec<Rect> {
        match self {
            Self::MovingGroup { previews, .. } => previews.clone(),
            _ => self.preview_rect().into_iter().collect(),
        }
    }
}

/// One target of an atomic multi-node move (world coordinates).
///
/// The view freezes the press-time selection set and each node's original box;
/// every target is the original box translated by one shared world delta.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeMove {
    pub node: String,
    pub x: f32,
    pub y: f32,
}

/// One committed change produced when a gesture ends.
#[derive(Debug, Clone, PartialEq)]
pub enum CanvasIntent {
    MoveNode {
        node: String,
        x: f32,
        y: f32,
    },
    /// One atomic core `move_nodes` for the whole frozen selection.
    MoveNodes {
        moves: Vec<NodeMove>,
    },
    /// East/south handles: size only (core `resize_node`). Only the touched
    /// axes are `Some`; an untouched width/height stays `None` so the document
    /// value is not rewritten.
    ResizeNode {
        node: String,
        width: Option<f32>,
        height: Option<f32>,
    },
    /// North/west handles: one `update_node` geometry patch. Only fields that
    /// actually changed from the origin are `Some`.
    UpdateNodeGeometry {
        node: String,
        x: Option<f32>,
        y: Option<f32>,
        width: Option<f32>,
        height: Option<f32>,
    },
    Connect {
        from: String,
        to: String,
    },
    SetViewport {
        pan: Point,
    },
}

/// The view's interaction state.
#[derive(Debug, Clone, PartialEq)]
pub struct CanvasView {
    pub viewport: Viewport,
    pub tool: Tool,
    pub selection: Vec<String>,
    pub hovered: Option<String>,
    pub drag: DragSession,
}

impl CanvasView {
    #[must_use]
    pub fn new(viewport: Viewport) -> Self {
        Self {
            viewport,
            tool: Tool::Select,
            selection: Vec::new(),
            hovered: None,
            drag: DragSession::None,
        }
    }

    #[must_use]
    pub fn canvas_to_world(&self, canvas: Point) -> Point {
        self.viewport.canvas_to_world(canvas)
    }

    #[must_use]
    pub fn world_to_canvas(&self, world: Point) -> Point {
        self.viewport.world_to_canvas(world)
    }

    /// Selects a single node (click).
    pub fn select_only(&mut self, node: &str) {
        self.selection.clear();
        self.selection.push(node.to_owned());
    }

    /// Adds/removes a node from the selection (shift-click).
    pub fn toggle_selection(&mut self, node: &str) {
        if let Some(index) = self.selection.iter().position(|id| id == node) {
            self.selection.remove(index);
        } else {
            self.selection.push(node.to_owned());
        }
    }

    pub fn clear_selection(&mut self) {
        self.selection.clear();
    }

    #[must_use]
    pub fn is_selected(&self, node: &str) -> bool {
        self.selection.iter().any(|id| id == node)
    }

    pub fn set_hovered(&mut self, node: Option<&str>) {
        self.hovered = node.map(str::to_owned);
    }

    fn check_viewport(&self) -> Result<(), CanvasInputError> {
        if is_valid_viewport(self.viewport) {
            Ok(())
        } else {
            Err(CanvasInputError::InvalidViewport)
        }
    }

    fn check_pointer(&self, canvas: Point) -> Result<(), CanvasInputError> {
        if is_finite_point(canvas) {
            Ok(())
        } else {
            Err(CanvasInputError::NonFinitePointer)
        }
    }

    /// Starts panning from a canvas point (space/middle drag or Pan tool).
    pub fn begin_pan(&mut self, canvas: Point) -> Result<(), CanvasInputError> {
        self.check_viewport()?;
        self.check_pointer(canvas)?;
        self.drag = DragSession::Panning {
            press_canvas: canvas,
            last_canvas: canvas,
            start_pan: self.viewport.pan,
            moved: false,
        };
        Ok(())
    }

    /// Starts moving `node`; `origin` is its box in world space at press time.
    pub fn begin_move(
        &mut self,
        node: &str,
        press_canvas: Point,
        origin: Rect,
    ) -> Result<(), CanvasInputError> {
        self.check_viewport()?;
        self.check_pointer(press_canvas)?;
        if !is_valid_node_rect(origin) {
            return Err(CanvasInputError::InvalidRect);
        }
        let grab_world = self.canvas_to_world(press_canvas);
        if !grab_world.is_finite() {
            return Err(CanvasInputError::TransformOverflow);
        }
        self.drag = DragSession::Moving {
            node: node.to_owned(),
            press_canvas,
            grab_world,
            origin,
            preview: origin,
            moved: false,
        };
        Ok(())
    }

    /// Starts one atomic group move. `nodes` is the frozen press-time selection
    /// with each node's original world box; no node is moved locally.
    pub fn begin_move_group(
        &mut self,
        nodes: Vec<(String, Rect)>,
        press_canvas: Point,
    ) -> Result<(), CanvasInputError> {
        self.check_viewport()?;
        self.check_pointer(press_canvas)?;
        if nodes.is_empty() {
            return Err(CanvasInputError::InvalidRect);
        }
        let mut seen = Vec::with_capacity(nodes.len());
        for (id, rect) in &nodes {
            if !is_valid_node_rect(*rect) || seen.iter().any(|known| known == id) {
                return Err(CanvasInputError::InvalidRect);
            }
            seen.push(id.as_str());
        }
        let grab_world = self.canvas_to_world(press_canvas);
        if !grab_world.is_finite() {
            return Err(CanvasInputError::TransformOverflow);
        }
        let previews = nodes.iter().map(|(_, rect)| *rect).collect();
        self.drag = DragSession::MovingGroup {
            nodes,
            press_canvas,
            grab_world,
            previews,
            moved: false,
        };
        Ok(())
    }

    /// Press on a node that belongs to a multi-selection: handles still resize
    /// the pressed node, otherwise the whole frozen selection moves together.
    pub fn begin_node_press_group(
        &mut self,
        node: &str,
        canvas: Point,
        nodes: Vec<(String, Rect)>,
        min_size: Size,
        handle_radius: f32,
    ) -> Result<(), CanvasInputError> {
        self.check_viewport()?;
        self.check_pointer(canvas)?;
        if nodes.len() < 2 {
            return Err(CanvasInputError::InvalidRect);
        }
        if !is_valid_node_min_size(min_size) {
            return Err(CanvasInputError::InvalidMinSize);
        }
        if !handle_radius.is_finite() || handle_radius < 0.0 {
            return Err(CanvasInputError::InvalidHandleRadius);
        }
        let Some(origin_world) = nodes
            .iter()
            .find(|(id, _)| id == node)
            .map(|(_, rect)| *rect)
        else {
            return Err(CanvasInputError::InvalidRect);
        };
        let top_left = self.world_to_canvas(Point::new(origin_world.x, origin_world.y));
        if !top_left.is_finite() {
            return Err(CanvasInputError::TransformOverflow);
        }
        let origin_canvas = Rect::new(
            top_left.x,
            top_left.y,
            origin_world.w * self.viewport.zoom,
            origin_world.h * self.viewport.zoom,
        );
        match handle_at(origin_canvas, canvas, handle_radius) {
            Some(handle) => self.begin_resize(node, handle, canvas, origin_world, min_size),
            None => self.begin_move_group(nodes, canvas),
        }
    }

    /// Starts resizing `node` from `handle`; `origin` is its world box.
    pub fn begin_resize(
        &mut self,
        node: &str,
        handle: ResizeHandle,
        press_canvas: Point,
        origin: Rect,
        min_size: Size,
    ) -> Result<(), CanvasInputError> {
        self.check_viewport()?;
        self.check_pointer(press_canvas)?;
        if !is_valid_node_rect(origin) {
            return Err(CanvasInputError::InvalidRect);
        }
        if !is_valid_node_min_size(min_size) {
            return Err(CanvasInputError::InvalidMinSize);
        }
        let grab_world = self.canvas_to_world(press_canvas);
        if !grab_world.is_finite() {
            return Err(CanvasInputError::TransformOverflow);
        }
        self.drag = DragSession::Resizing {
            node: node.to_owned(),
            handle,
            press_canvas,
            grab_world,
            origin,
            min_size,
            preview: origin,
            moved: false,
        };
        Ok(())
    }

    /// Starts dragging a connection out of `from`'s output port.
    pub fn begin_connect(
        &mut self,
        from: &str,
        press_canvas: Point,
    ) -> Result<(), CanvasInputError> {
        self.check_viewport()?;
        self.check_pointer(press_canvas)?;
        let origin_world = self.canvas_to_world(press_canvas);
        if !origin_world.is_finite() {
            return Err(CanvasInputError::TransformOverflow);
        }
        self.drag = DragSession::Connecting {
            from: from.to_owned(),
            origin_world,
            pointer_world: origin_world,
            target: None,
        };
        Ok(())
    }

    /// Convenience for a left press on a node box: resize when the press is on
    /// a handle within `radius` canvas points, otherwise move.
    pub fn begin_node_press(
        &mut self,
        node: &str,
        canvas: Point,
        origin_world: Rect,
        min_size: Size,
        handle_radius: f32,
    ) -> Result<(), CanvasInputError> {
        self.check_viewport()?;
        self.check_pointer(canvas)?;
        if !is_valid_node_rect(origin_world) {
            return Err(CanvasInputError::InvalidRect);
        }
        if !is_valid_node_min_size(min_size) {
            return Err(CanvasInputError::InvalidMinSize);
        }
        if !handle_radius.is_finite() || handle_radius < 0.0 {
            return Err(CanvasInputError::InvalidHandleRadius);
        }

        let top_left = self.world_to_canvas(Point::new(origin_world.x, origin_world.y));
        if !top_left.is_finite() {
            return Err(CanvasInputError::TransformOverflow);
        }
        let origin_canvas = Rect::new(
            top_left.x,
            top_left.y,
            origin_world.w * self.viewport.zoom,
            origin_world.h * self.viewport.zoom,
        );
        match handle_at(origin_canvas, canvas, handle_radius) {
            Some(handle) => self.begin_resize(node, handle, canvas, origin_world, min_size),
            None => self.begin_move(node, canvas, origin_world),
        }
    }

    /// Updates the active gesture with the current pointer position.
    ///
    /// `hovered` is the node under the pointer (used while connecting).
    /// Invalid pointers are ignored and leave the preview unchanged (U-R5).
    pub fn update_pointer(&mut self, canvas: Point, hovered: Option<&str>) {
        if !is_finite_point(canvas) || !is_valid_viewport(self.viewport) {
            return;
        }
        let world = self.canvas_to_world(canvas);
        if !world.is_finite() {
            // Finite canvas point that the transform blew up: keep the last
            // valid state (U-R5-a).
            return;
        }
        match &mut self.drag {
            DragSession::None => {}
            DragSession::Panning {
                press_canvas,
                last_canvas,
                moved,
                ..
            } => {
                let delta = canvas - *last_canvas;
                let candidate = self.viewport.pan + delta;
                if !candidate.is_finite() {
                    return;
                }
                *last_canvas = canvas;
                self.viewport.pan = candidate;
                *moved = *moved || canvas.distance_to(*press_canvas) >= DRAG_THRESHOLD;
            }
            DragSession::Moving {
                press_canvas,
                grab_world,
                origin,
                preview,
                moved,
                ..
            } => {
                let candidate = origin.translated(world - *grab_world);
                if !is_valid_node_rect(candidate) {
                    return;
                }
                *preview = candidate;
                *moved = *moved || canvas.distance_to(*press_canvas) >= DRAG_THRESHOLD;
            }
            DragSession::MovingGroup {
                nodes,
                press_canvas,
                grab_world,
                previews,
                moved,
            } => {
                let delta = world - *grab_world;
                let mut candidates = Vec::with_capacity(nodes.len());
                for (_, origin) in nodes.iter() {
                    let candidate = origin.translated(delta);
                    // One invalid target rejects the whole preview update; the
                    // group never partially advances.
                    if !is_valid_node_rect(candidate) {
                        return;
                    }
                    candidates.push(candidate);
                }
                *previews = candidates;
                *moved = *moved || canvas.distance_to(*press_canvas) >= DRAG_THRESHOLD;
            }
            DragSession::Resizing {
                handle,
                press_canvas,
                grab_world,
                origin,
                min_size,
                preview,
                moved,
                ..
            } => {
                let candidate = resize_rect(*origin, *handle, world - *grab_world, *min_size);
                if !is_valid_node_rect(candidate) {
                    return;
                }
                *preview = candidate;
                *moved = *moved
                    || touched_canvas_delta(*handle, *press_canvas, canvas) >= DRAG_THRESHOLD;
            }
            DragSession::Connecting {
                pointer_world,
                target,
                ..
            } => {
                *pointer_world = world;
                *target = hovered.map(str::to_owned);
            }
        }
    }

    /// Ends the gesture and returns the single intent to commit, if any.
    pub fn end_drag(&mut self) -> Option<CanvasIntent> {
        if !is_valid_viewport(self.viewport) {
            self.cancel_drag();
            return None;
        }
        let session = std::mem::replace(&mut self.drag, DragSession::None);
        match session {
            DragSession::None => None,
            DragSession::Panning {
                start_pan, moved, ..
            } => {
                if moved && self.viewport.pan.is_finite() {
                    Some(CanvasIntent::SetViewport {
                        pan: self.viewport.pan,
                    })
                } else {
                    // A short pan must not leave a local offset behind (U-R3).
                    self.viewport.pan = start_pan;
                    None
                }
            }
            DragSession::Moving {
                node,
                preview,
                moved,
                ..
            } => (moved && is_valid_node_rect(preview)).then_some(CanvasIntent::MoveNode {
                node,
                x: preview.x,
                y: preview.y,
            }),
            DragSession::MovingGroup {
                nodes,
                previews,
                moved,
                ..
            } => {
                if !moved
                    || previews.len() != nodes.len()
                    || !previews.iter().all(|p| is_valid_node_rect(*p))
                {
                    None
                } else {
                    Some(CanvasIntent::MoveNodes {
                        moves: nodes
                            .iter()
                            .zip(previews.iter())
                            .map(|((id, _), preview)| NodeMove {
                                node: id.clone(),
                                x: preview.x,
                                y: preview.y,
                            })
                            .collect(),
                    })
                }
            }
            DragSession::Resizing {
                node,
                handle,
                origin,
                preview,
                moved,
                ..
            } => {
                if !moved || preview == origin || !is_valid_node_rect(preview) {
                    return None;
                }
                let x = (handle.touches_left() && preview.x != origin.x).then_some(preview.x);
                let y = (handle.touches_top() && preview.y != origin.y).then_some(preview.y);
                let width = ((handle.touches_left() || handle.touches_right())
                    && preview.w != origin.w)
                    .then_some(preview.w);
                let height = ((handle.touches_top() || handle.touches_bottom())
                    && preview.h != origin.h)
                    .then_some(preview.h);
                if x.is_none() && y.is_none() && width.is_none() && height.is_none() {
                    None
                } else if handle.touches_top() || handle.touches_left() {
                    Some(CanvasIntent::UpdateNodeGeometry {
                        node,
                        x,
                        y,
                        width,
                        height,
                    })
                } else {
                    Some(CanvasIntent::ResizeNode {
                        node,
                        width,
                        height,
                    })
                }
            }
            DragSession::Connecting { from, target, .. } => {
                target.map(|to| CanvasIntent::Connect { from, to })
            }
        }
    }

    /// Start/end points of the in-progress connection line, for painting.
    pub fn connection_preview(&self) -> Option<(Point, Point)> {
        match &self.drag {
            DragSession::Connecting {
                origin_world,
                pointer_world,
                ..
            } => Some((*origin_world, *pointer_world)),
            _ => None,
        }
    }

    /// Switches the active tool; cancels any gesture started by the old tool.
    /// The hand tool returns with the UI-R1 floating toolbar.
    #[allow(dead_code)]
    pub fn set_tool(&mut self, tool: Tool) {
        if tool != self.tool {
            self.cancel_drag();
            self.tool = tool;
        }
    }

    /// Drops the gesture without producing an intent (Escape / focus loss).
    pub fn cancel_drag(&mut self) {
        if let DragSession::Panning { start_pan, .. } = self.drag {
            self.viewport.pan = start_pan;
        }
        self.drag = DragSession::None;
    }
}

/// Canvas-space distance moved on the axes the handle actually touches, so an
/// east drag ignores vertical jitter (U-R4: canvas points, zoom independent).
fn touched_canvas_delta(handle: ResizeHandle, from: Point, to: Point) -> f32 {
    let dx = (to.x - from.x).abs();
    let dy = (to.y - from.y).abs();
    match (
        handle.touches_left() || handle.touches_right(),
        handle.touches_top() || handle.touches_bottom(),
    ) {
        (true, true) => dx.max(dy),
        (true, false) => dx,
        (false, true) => dy,
        (false, false) => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> CanvasView {
        CanvasView::new(Viewport::new(Point::new(80.0, 70.0), 1.0))
    }

    fn node_box() -> Rect {
        Rect::new(100.0, 100.0, 200.0, 100.0)
    }

    #[test]
    fn move_preview_follows_pointer_and_commits_once() {
        let mut view = view();
        assert!(
            view.begin_move("node-a", Point::new(230.0, 220.0), node_box())
                .is_ok()
        );

        view.update_pointer(Point::new(250.0, 220.0), None);
        assert_eq!(
            view.drag.preview_rect(),
            Some(Rect::new(120.0, 100.0, 200.0, 100.0))
        );

        assert_eq!(
            view.end_drag(),
            Some(CanvasIntent::MoveNode {
                node: "node-a".to_owned(),
                x: 120.0,
                y: 100.0,
            })
        );
        assert!(!view.drag.is_active());
        assert_eq!(view.end_drag(), None, "intent must be produced once");
    }

    #[test]
    fn tiny_press_is_not_a_move() {
        let mut view = view();
        assert!(
            view.begin_move("node-a", Point::new(150.0, 150.0), node_box())
                .is_ok()
        );
        view.update_pointer(Point::new(151.0, 150.0), None);
        assert_eq!(view.end_drag(), None);
    }

    #[test]
    fn threshold_is_canvas_points_at_any_zoom() {
        for zoom in [0.2_f32, 1.0, 2.5] {
            let mut view = CanvasView::new(Viewport::new(Point::ZERO, zoom));
            assert!(
                view.begin_move("n", Point::new(100.0, 100.0), node_box())
                    .is_ok()
            );
            view.update_pointer(Point::new(101.9, 100.0), None);
            assert_eq!(
                view.end_drag(),
                None,
                "1.9 canvas points is below the threshold at zoom {zoom}"
            );

            let mut view = CanvasView::new(Viewport::new(Point::ZERO, zoom));
            assert!(
                view.begin_move("n", Point::new(100.0, 100.0), node_box())
                    .is_ok()
            );
            view.update_pointer(Point::new(102.0, 100.0), None);
            assert!(
                matches!(view.end_drag(), Some(CanvasIntent::MoveNode { .. })),
                "2 canvas points must commit at zoom {zoom}"
            );
        }
    }

    #[test]
    fn resize_respects_min_size_and_commits_box() {
        let mut view = view();
        assert!(
            view.begin_resize(
                "node-a",
                ResizeHandle::SouthEast,
                Point::new(300.0, 200.0),
                node_box(),
                Size::new(60.0, 40.0),
            )
            .is_ok()
        );
        view.update_pointer(Point::new(80.0, 70.0), None);
        assert_eq!(
            view.end_drag(),
            Some(CanvasIntent::ResizeNode {
                node: "node-a".to_owned(),
                width: Some(60.0),
                height: Some(40.0),
            })
        );
    }

    #[test]
    fn east_resize_keeps_small_untouched_height() {
        let mut view = view();
        let origin = Rect::new(100.0, 100.0, 200.0, 10.0);
        assert!(
            view.begin_resize(
                "node-a",
                ResizeHandle::East,
                Point::new(380.0, 200.0),
                origin,
                Size::new(40.0, 40.0),
            )
            .is_ok()
        );
        // 30 canvas points to the right -> width 230, height must stay 10.
        view.update_pointer(Point::new(410.0, 200.0), None);
        assert_eq!(
            view.end_drag(),
            Some(CanvasIntent::ResizeNode {
                node: "node-a".to_owned(),
                width: Some(230.0),
                height: None,
            })
        );
    }

    #[test]
    fn north_resize_writes_only_y_and_height() {
        let mut view = view();
        let origin = Rect::new(100.0, 100.0, 200.0, 100.0);
        assert!(
            view.begin_resize(
                "node-a",
                ResizeHandle::North,
                Point::new(200.0, 100.0),
                origin,
                Size::new(1.0, 1.0),
            )
            .is_ok()
        );
        view.update_pointer(Point::new(200.0, 90.0), None);
        assert_eq!(
            view.end_drag(),
            Some(CanvasIntent::UpdateNodeGeometry {
                node: "node-a".to_owned(),
                x: None,
                y: Some(90.0),
                width: None,
                height: Some(110.0),
            })
        );
    }

    #[test]
    fn north_west_resize_maps_to_one_geometry_patch() {
        let mut view = view();
        let origin = Rect::new(100.0, 100.0, 200.0, 100.0);
        assert!(
            view.begin_resize(
                "node-a",
                ResizeHandle::NorthWest,
                Point::new(180.0, 170.0),
                origin,
                Size::new(1.0, 1.0),
            )
            .is_ok()
        );
        view.update_pointer(Point::new(170.0, 160.0), None);
        assert_eq!(
            view.end_drag(),
            Some(CanvasIntent::UpdateNodeGeometry {
                node: "node-a".to_owned(),
                x: Some(90.0),
                y: Some(90.0),
                width: Some(210.0),
                height: Some(110.0),
            })
        );
    }

    #[test]
    fn zero_displacement_resize_produces_no_intent() {
        let mut view = view();
        assert!(
            view.begin_resize(
                "node-a",
                ResizeHandle::SouthEast,
                Point::new(380.0, 270.0),
                node_box(),
                Size::new(1.0, 1.0),
            )
            .is_ok()
        );
        view.update_pointer(Point::new(381.0, 270.0), None);
        assert_eq!(view.end_drag(), None);
    }

    #[test]
    fn connect_requires_a_target() {
        let mut view = view();
        assert!(
            view.begin_connect("node-a", Point::new(300.0, 150.0))
                .is_ok()
        );
        view.update_pointer(Point::new(400.0, 150.0), None);
        assert_eq!(view.end_drag(), None, "no target must not create an edge");

        assert!(
            view.begin_connect("node-a", Point::new(300.0, 150.0))
                .is_ok()
        );
        view.update_pointer(Point::new(400.0, 150.0), Some("node-b"));
        assert_eq!(
            view.end_drag(),
            Some(CanvasIntent::Connect {
                from: "node-a".to_owned(),
                to: "node-b".to_owned(),
            })
        );
    }

    #[test]
    fn pan_commits_viewport_when_moved() {
        let mut view = view();
        assert!(view.begin_pan(Point::new(100.0, 100.0)).is_ok());
        view.update_pointer(Point::new(140.0, 90.0), None);
        assert_eq!(
            view.end_drag(),
            Some(CanvasIntent::SetViewport {
                pan: Point::new(120.0, 60.0),
            })
        );
    }

    #[test]
    fn short_pans_do_not_accumulate_offset() {
        let mut view = view();
        let start = view.viewport.pan;
        for _ in 0..3 {
            assert!(view.begin_pan(Point::new(100.0, 100.0)).is_ok());
            view.update_pointer(Point::new(101.0, 100.0), None);
            assert_eq!(view.end_drag(), None);
            assert_eq!(
                view.viewport.pan, start,
                "short pan must restore its offset"
            );
        }
    }

    #[test]
    fn cancel_restores_pan_and_produces_no_intent() {
        let mut view = view();
        let before = view.viewport.pan;
        assert!(view.begin_pan(Point::new(100.0, 100.0)).is_ok());
        view.update_pointer(Point::new(150.0, 130.0), None);
        view.cancel_drag();
        assert_eq!(view.viewport.pan, before);
        assert_eq!(view.end_drag(), None);
    }

    #[test]
    fn press_on_handle_starts_resize_instead_of_move() {
        let mut view = view();
        assert!(
            view.begin_node_press(
                "node-a",
                Point::new(380.0, 270.0),
                node_box(),
                Size::new(1.0, 1.0),
                6.0,
            )
            .is_ok()
        );
        assert!(matches!(
            view.drag,
            DragSession::Resizing {
                handle: ResizeHandle::SouthEast,
                ..
            }
        ));
    }

    #[test]
    fn invalid_inputs_are_refused_without_state_change() {
        let mut view = view();
        assert_eq!(
            view.begin_move("a", Point::new(f32::NAN, 0.0), node_box()),
            Err(CanvasInputError::NonFinitePointer)
        );
        assert_eq!(
            view.begin_move("a", Point::ZERO, Rect::new(f32::NAN, 0.0, 1.0, 1.0)),
            Err(CanvasInputError::InvalidRect)
        );
        assert_eq!(
            view.begin_resize(
                "a",
                ResizeHandle::East,
                Point::ZERO,
                node_box(),
                Size::new(-1.0, 1.0),
            ),
            Err(CanvasInputError::InvalidMinSize)
        );
        assert_eq!(
            view.begin_pan(Point::ZERO),
            Ok(()),
            "valid pan is still accepted"
        );
        view.cancel_drag();

        let mut zero_zoom = CanvasView::new(Viewport::new(Point::ZERO, 0.0));
        assert_eq!(
            zero_zoom.begin_pan(Point::ZERO),
            Err(CanvasInputError::InvalidViewport)
        );
        assert_eq!(zero_zoom.end_drag(), None);
        assert!(!zero_zoom.drag.is_active());
    }

    #[test]
    fn finite_pointer_that_overflows_the_transform_is_refused() {
        // f32::MAX is finite, but at zoom 0.2 the world coordinate is +inf.
        let mut view = CanvasView::new(Viewport::new(Point::ZERO, 0.2));
        assert_eq!(
            view.begin_move(
                "a",
                Point::new(f32::MAX, 0.0),
                Rect::new(0.0, 0.0, 10.0, 10.0)
            ),
            Err(CanvasInputError::TransformOverflow)
        );
        assert!(!view.drag.is_active());
        assert_eq!(
            view.begin_resize(
                "a",
                ResizeHandle::East,
                Point::new(0.0, f32::MAX),
                Rect::new(0.0, 0.0, 10.0, 10.0),
                Size::new(1.0, 1.0),
            ),
            Err(CanvasInputError::TransformOverflow)
        );
    }

    #[test]
    fn overflowing_move_preview_keeps_origin_and_emits_nothing() {
        let mut view = CanvasView::new(Viewport::new(Point::ZERO, 1.0));
        let origin = Rect::new(9_999_999.0, 0.0, 10.0, 10.0);
        assert!(view.begin_move("a", Point::ZERO, origin).is_ok());
        // Finite pointer, but the translated origin leaves the contract bound.
        view.update_pointer(Point::new(1_000_000.0, 0.0), None);
        assert_eq!(view.drag.preview_rect(), Some(origin));
        assert_eq!(view.end_drag(), None);
    }

    #[test]
    fn overflowing_resize_preview_keeps_origin_and_emits_nothing() {
        let mut view = CanvasView::new(Viewport::new(Point::ZERO, 1.0));
        let origin = Rect::new(0.0, 0.0, 9_000.0, 9_000.0);
        assert!(
            view.begin_resize(
                "a",
                ResizeHandle::SouthEast,
                Point::new(9_000.0, 9_000.0),
                origin,
                Size::new(1.0, 1.0),
            )
            .is_ok()
        );
        // 2000 pt -> width/height 11000, outside the 1–10000 contract.
        view.update_pointer(Point::new(11_000.0, 11_000.0), None);
        assert_eq!(view.drag.preview_rect(), Some(origin));
        assert_eq!(view.end_drag(), None);
    }

    #[test]
    fn overflowing_pan_is_not_written() {
        let mut view = CanvasView::new(Viewport::new(Point::new(f32::MAX / 2.0, 0.0), 1.0));
        let start = view.viewport.pan;
        assert!(view.begin_pan(Point::new(0.0, 0.0)).is_ok());
        view.update_pointer(Point::new(f32::MAX, 0.0), None);
        assert_eq!(view.viewport.pan, start, "overflow must not move the pan");
        assert_eq!(view.end_drag(), None);
    }

    #[test]
    fn empty_node_and_zero_minimum_are_refused() {
        let mut view = view();
        assert_eq!(
            view.begin_move("a", Point::ZERO, Rect::new(0.0, 0.0, 0.0, 10.0)),
            Err(CanvasInputError::InvalidRect)
        );
        assert_eq!(
            view.begin_resize(
                "a",
                ResizeHandle::East,
                Point::ZERO,
                Rect::new(0.0, 0.0, 10.0, 10.0),
                Size::new(0.0, 1.0),
            ),
            Err(CanvasInputError::InvalidMinSize)
        );
        assert!(!view.drag.is_active());
    }

    #[test]
    fn contract_zoom_below_ui_range_is_still_usable() {
        // Reading a document at zoom 0.05 must not be forced to the 0.2 UI range.
        let mut view = CanvasView::new(Viewport::new(Point::ZERO, 0.05));
        assert!(
            view.begin_move("a", Point::new(0.0, 0.0), Rect::new(0.0, 0.0, 10.0, 10.0))
                .is_ok()
        );
        view.update_pointer(Point::new(10.0, 0.0), None);
        assert!(matches!(
            view.end_drag(),
            Some(CanvasIntent::MoveNode { .. })
        ));
    }

    #[test]
    fn non_finite_pointer_during_drag_keeps_preview_and_emits_nothing() {
        let mut view = view();
        assert!(
            view.begin_move("a", Point::new(150.0, 150.0), node_box())
                .is_ok()
        );
        view.update_pointer(Point::new(f32::INFINITY, 0.0), None);
        assert_eq!(view.drag.preview_rect(), Some(node_box()));
        assert_eq!(view.end_drag(), None);
    }

    #[test]
    fn selection_helpers() {
        let mut view = view();
        view.select_only("a");
        view.toggle_selection("b");
        assert!(view.is_selected("a") && view.is_selected("b"));
        view.toggle_selection("a");
        assert!(!view.is_selected("a"));
        view.clear_selection();
        assert!(view.selection.is_empty());
    }

    /// §9.22: the frozen press-time selection moves with one shared world delta
    /// at zoom != 1 and commits as one `MoveNodes` intent.
    #[test]
    fn group_move_applies_one_world_delta_at_zoom_two() {
        let mut view = CanvasView::new(Viewport::new(Point::new(0.0, 0.0), 2.0));
        let nodes = vec![
            (String::from("a"), Rect::new(100.0, 100.0, 200.0, 100.0)),
            (String::from("b"), Rect::new(400.0, 300.0, 80.0, 60.0)),
        ];
        // Canvas point inside node a (world 125,125 at zoom 2).
        let press = Point::new(250.0, 250.0);
        assert!(
            view.begin_move_group(nodes.clone(), press).is_ok(),
            "group move starts"
        );
        // 40x20 canvas points = 20x10 world at zoom 2, applied to both nodes.
        view.update_pointer(Point::new(290.0, 270.0), None);
        assert_eq!(
            view.drag.preview_rects(),
            vec![
                Rect::new(120.0, 110.0, 200.0, 100.0),
                Rect::new(420.0, 310.0, 80.0, 60.0)
            ],
            "every preview shifts by the same world delta"
        );
        let intent = view.end_drag().expect("group intent");
        assert_eq!(
            intent,
            CanvasIntent::MoveNodes {
                moves: vec![
                    NodeMove {
                        node: String::from("a"),
                        x: 120.0,
                        y: 110.0
                    },
                    NodeMove {
                        node: String::from("b"),
                        x: 420.0,
                        y: 310.0
                    }
                ]
            }
        );
    }

    /// A press on a handle inside a multi-selection still resizes only the
    /// pressed node; the group move is not entered through a handle.
    #[test]
    fn group_press_on_a_handle_keeps_single_node_resize() {
        let mut view = CanvasView::new(Viewport::new(Point::new(0.0, 0.0), 2.0));
        let nodes = vec![
            (String::from("a"), Rect::new(100.0, 100.0, 200.0, 100.0)),
            (String::from("b"), Rect::new(400.0, 300.0, 80.0, 60.0)),
        ];
        // Node a's canvas top-left is (200,200); press on the NW handle.
        assert!(
            view.begin_node_press_group(
                "a",
                Point::new(201.0, 201.0),
                nodes,
                Size::new(60.0, 40.0),
                6.0,
            )
            .is_ok()
        );
        assert!(matches!(
            view.drag,
            DragSession::Resizing {
                ref node,
                ..
            } if node == "a"
        ));
    }

    #[test]
    fn group_move_short_press_and_cancel_produce_no_intent() {
        let mut view = CanvasView::new(Viewport::new(Point::new(0.0, 0.0), 2.0));
        let nodes = vec![
            (String::from("a"), Rect::new(100.0, 100.0, 200.0, 100.0)),
            (String::from("b"), Rect::new(400.0, 300.0, 80.0, 60.0)),
        ];
        let press = Point::new(250.0, 250.0);
        assert!(view.begin_move_group(nodes.clone(), press).is_ok());
        view.update_pointer(Point::new(251.0, 250.0), None);
        assert_eq!(view.end_drag(), None, "below the drag threshold");
        assert!(view.begin_move_group(nodes, press).is_ok());
        view.update_pointer(Point::new(300.0, 300.0), None);
        view.cancel_drag();
        assert_eq!(view.drag, DragSession::None);
        assert_eq!(view.end_drag(), None, "a cancelled gesture commits nothing");
    }

    /// One invalid target rejects the whole preview update; the group never
    /// advances partially.
    #[test]
    fn group_move_invalid_target_keeps_the_whole_preview() {
        let mut view = CanvasView::new(Viewport::new(Point::new(0.0, 0.0), 2.0));
        let nodes = vec![
            (String::from("a"), Rect::new(100.0, 100.0, 200.0, 100.0)),
            (String::from("b"), Rect::new(400.0, 300.0, 80.0, 60.0)),
        ];
        let press = Point::new(250.0, 250.0);
        assert!(view.begin_move_group(nodes, press).is_ok());
        let before = view.drag.preview_rects();
        // A world delta of 1e8 makes the target box invalid.
        view.update_pointer(Point::new(250.0 + 2.0e8, 250.0), None);
        assert_eq!(view.drag.preview_rects(), before, "no partial preview");
        assert_eq!(view.end_drag(), None);
    }

    #[test]
    fn group_move_rejects_empty_or_duplicate_nodes() {
        let mut view = view();
        assert_eq!(
            view.begin_move_group(Vec::new(), Point::new(10.0, 10.0)),
            Err(CanvasInputError::InvalidRect)
        );
        assert_eq!(
            view.begin_move_group(
                vec![
                    (String::from("a"), node_box()),
                    (String::from("a"), node_box()),
                ],
                Point::new(10.0, 10.0)
            ),
            Err(CanvasInputError::InvalidRect)
        );
        assert_eq!(view.drag, DragSession::None);
    }
}
