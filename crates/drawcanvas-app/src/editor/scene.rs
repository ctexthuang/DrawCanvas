//! Render snapshot and hit-testing for the editor scene.
//!
//! This is a **view-side projection** for painting and pointer hit-testing; it
//! is not a second document contract. Once `drawcanvas-core` is linked into the
//! app crate, the projection is filled from the core document (one mapping
//! function), and commands are still dispatched as core requests.

use crate::canvas::geometry::{Point, Rect, Size, Viewport};

use super::model::{ConnectionView, DocumentView, NodeView};

/// Smallest node box the buttons/handles allow while editing (contract 1–10000).
pub const NODE_MIN_SIZE: Size = Size::new(60.0, 40.0);

/// Canvas-space radius for resize-handle and port hit testing.
pub const HANDLE_HIT_RADIUS: f32 = 6.0;

/// One node's render data (world-space geometry).
#[derive(Debug, Clone, PartialEq)]
pub struct SceneNode {
    pub id: String,
    pub title: String,
    /// Contract node type key (`prompt`, `image`, ...).
    pub type_key: String,
    /// Display label for the contract node type.
    pub kind: String,
    pub rect: Rect,
    /// Editable prompt/note text; `None` for other node types.
    pub text: Option<String>,
    /// Managed image file name when the node has one (never a local path).
    pub image_file: Option<String>,
    pub image_files: Vec<String>,
    pub collapsed: bool,
    /// Persisted node accent (`#rrggbb`), if any.
    pub color: Option<String>,
    pub subtitle: Option<String>,
    pub model_key: Option<String>,
    pub image_size: Option<String>,
    pub generation_count: Option<u8>,
    pub generation_status: Option<String>,
}

/// One edge between two nodes; endpoints are resolved at paint time.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneConnection {
    pub id: String,
    pub from: String,
    pub to: String,
}

/// Everything the canvas paints, in world space.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub nodes: Vec<SceneNode>,
    pub connections: Vec<SceneConnection>,
    pub viewport: Viewport,
}

fn point_segment_distance(point: Point, start: Point, end: Point) -> f32 {
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let length_sq = dx * dx + dy * dy;
    if length_sq <= f32::EPSILON {
        return point.distance_to(start);
    }
    let t = (((point.x - start.x) * dx + (point.y - start.y) * dy) / length_sq).clamp(0.0, 1.0);
    point.distance_to(Point::new(start.x + t * dx, start.y + t * dy))
}

fn cubic_at(start: Point, c1: Point, c2: Point, end: Point, t: f32) -> Point {
    let u = 1.0 - t;
    Point::new(
        u * u * u * start.x + 3.0 * u * u * t * c1.x + 3.0 * u * t * t * c2.x + t * t * t * end.x,
        u * u * u * start.y + 3.0 * u * u * t * c1.y + 3.0 * u * t * t * c2.y + t * t * t * end.y,
    )
}

fn scene_node(node: &NodeView) -> SceneNode {
    SceneNode {
        id: node.id.clone(),
        title: node.title.clone(),
        type_key: node.type_key.clone(),
        kind: node.kind.clone(),
        rect: node.rect,
        text: node.text.clone(),
        image_file: node.image_file.clone(),
        image_files: node.image_files.clone(),
        collapsed: node.collapsed,
        color: node.color.clone(),
        subtitle: node.subtitle.clone(),
        model_key: node.model_key.clone(),
        image_size: node.image_size.clone(),
        generation_count: node.generation_count,
        generation_status: node.generation_status.clone(),
    }
}

fn scene_connection(connection: &ConnectionView) -> SceneConnection {
    SceneConnection {
        id: connection.id.clone(),
        from: connection.from.clone(),
        to: connection.to.clone(),
    }
}

impl Scene {
    #[must_use]
    pub fn empty(viewport: Viewport) -> Self {
        Self {
            nodes: Vec::new(),
            connections: Vec::new(),
            viewport,
        }
    }

    /// Projects an opened core document into paint/hit-test data.
    #[must_use]
    pub fn from_document(document: &DocumentView) -> Self {
        Self {
            nodes: document.nodes.iter().map(scene_node).collect(),
            connections: document.connections.iter().map(scene_connection).collect(),
            viewport: document.viewport,
        }
    }

    /// Topmost node under a world point (later nodes paint on top).
    #[must_use]
    pub fn node_at(&self, world: Point) -> Option<&SceneNode> {
        self.nodes
            .iter()
            .rev()
            .find(|node| node.rect.contains(world))
    }

    #[must_use]
    pub fn node(&self, id: &str) -> Option<&SceneNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Node box in canvas space under `viewport`.
    #[must_use]
    pub fn canvas_rect(&self, node: &SceneNode, viewport: Viewport) -> Rect {
        let top_left = viewport.world_to_canvas(Point::new(node.rect.x, node.rect.y));
        Rect::new(
            top_left.x,
            top_left.y,
            node.rect.w * viewport.zoom,
            node.rect.h * viewport.zoom,
        )
    }

    /// Output port centre (right edge) in canvas space, used to start a link.
    #[must_use]
    pub fn output_port_canvas(&self, node: &SceneNode, viewport: Viewport) -> Point {
        let rect = self.canvas_rect(node, viewport);
        Point::new(rect.right(), rect.center().y)
    }

    /// Output port in world space: the right edge at mid height.
    #[must_use]
    pub fn output_port_world(&self, node: &SceneNode) -> Point {
        Point::new(node.rect.right(), node.rect.center().y)
    }

    /// Input port in world space: the left edge at mid height.
    #[must_use]
    pub fn input_port_world(&self, node: &SceneNode) -> Point {
        Point::new(node.rect.x, node.rect.center().y)
    }

    /// Topmost connection within `tolerance` world units, tested against the
    /// same cubic path that is painted (port-to-port, not centre-to-centre).
    #[must_use]
    pub fn connection_at(&self, world: Point, tolerance: f32) -> Option<&SceneConnection> {
        self.connections.iter().rev().find(|connection| {
            let (Some(from), Some(to)) = (self.node(&connection.from), self.node(&connection.to))
            else {
                return false;
            };
            let start = self.output_port_world(from);
            let end = self.input_port_world(to);
            let bend = 80.0_f32.max((end.x - start.x).abs() * 0.45);
            let c1 = Point::new(start.x + bend, start.y);
            let c2 = Point::new(end.x - bend, end.y);
            let mut previous = start;
            for step in 1..=24 {
                let t = step as f32 / 24.0;
                let point = cubic_at(start, c1, c2, end, t);
                if point_segment_distance(world, previous, point) <= tolerance {
                    return true;
                }
                previous = point;
            }
            false
        })
    }

    /// World-space port endpoints for every resolvable connection.
    #[must_use]
    pub fn connection_endpoints(&self) -> Vec<(Point, Point)> {
        let mut out = Vec::with_capacity(self.connections.len());
        for connection in &self.connections {
            let (Some(from), Some(to)) = (self.node(&connection.from), self.node(&connection.to))
            else {
                continue;
            };
            out.push((self.output_port_world(from), self.input_port_world(to)));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, x: f32, y: f32) -> SceneNode {
        SceneNode {
            id: id.to_owned(),
            title: id.to_owned(),
            type_key: String::from("prompt"),
            kind: String::from("提示词"),
            rect: Rect::new(x, y, 200.0, 100.0),
            text: Some(String::new()),
            subtitle: Some(String::new()),
            color: None,
            image_file: None,
            image_files: Vec::new(),
            collapsed: false,
            model_key: None,
            image_size: None,
            generation_count: None,
            generation_status: None,
        }
    }

    fn scene() -> Scene {
        Scene {
            nodes: vec![node("a", 0.0, 0.0), node("b", 300.0, 0.0)],
            connections: vec![SceneConnection {
                id: String::from("e1"),
                from: String::from("a"),
                to: String::from("b"),
            }],
            viewport: Viewport::new(Point::new(80.0, 70.0), 2.0),
        }
    }

    #[test]
    fn hit_test_returns_topmost_node() {
        let scene = scene();
        assert_eq!(
            scene.node_at(Point::new(10.0, 10.0)).map(|n| n.id.as_str()),
            Some("a")
        );
        assert_eq!(
            scene
                .node_at(Point::new(310.0, 10.0))
                .map(|n| n.id.as_str()),
            Some("b")
        );
        assert_eq!(scene.node_at(Point::new(250.0, 10.0)), None);
    }

    #[test]
    fn canvas_rect_applies_pan_and_zoom() {
        let scene = scene();
        let a = scene.node("a").expect("node a");
        let rect = scene.canvas_rect(a, scene.viewport);
        assert!((rect.x - 80.0).abs() < 1e-3);
        assert!((rect.y - 70.0).abs() < 1e-3);
        assert!((rect.w - 400.0).abs() < 1e-3);
        assert!((rect.h - 200.0).abs() < 1e-3);
    }

    #[test]
    fn output_port_sits_on_the_right_edge() {
        let scene = scene();
        let a = scene.node("a").expect("node a");
        let port = scene.output_port_canvas(a, scene.viewport);
        assert!((port.x - 480.0).abs() < 1e-3);
        assert!((port.y - 170.0).abs() < 1e-3);
    }

    #[test]
    fn connection_endpoints_skip_dangling_edges() {
        let mut scene = scene();
        scene.connections.push(SceneConnection {
            id: String::from("e2"),
            from: String::from("a"),
            to: String::from("missing"),
        });
        let endpoints = scene.connection_endpoints();
        assert_eq!(endpoints.len(), 1);
        assert_eq!(endpoints[0].0, Point::new(200.0, 50.0));
        assert_eq!(endpoints[0].1, Point::new(300.0, 50.0));
    }

    #[test]
    fn empty_scene_has_no_nodes() {
        let scene = Scene::empty(Viewport::default());
        assert!(scene.nodes.is_empty());
        assert_eq!(scene.node_at(Point::ZERO), None);
        assert!(scene.connection_endpoints().is_empty());
    }

    #[test]
    fn connection_hit_test_selects_the_edge_not_the_nodes() {
        let scene = scene();
        // a: (0,0)-(200,100), b: (300,0)-(500,100); centers y=50.
        let hit = scene.connection_at(Point::new(250.0, 51.0), 4.0);
        assert_eq!(hit.map(|edge| edge.id.as_str()), Some("e1"));
        assert!(scene.connection_at(Point::new(250.0, 80.0), 4.0).is_none());
        // Port-to-port endpoints, not node centres.
        assert_eq!(scene.connection_endpoints()[0].0, Point::new(200.0, 50.0));
    }

    #[test]
    fn document_projection_preserves_ids_geometry_and_media() {
        let document = DocumentView {
            document_id: String::from("doc"),
            name: String::from("画布"),
            nodes: vec![
                NodeView {
                    id: String::from("a"),
                    type_key: String::from("image"),
                    kind: String::from("图片"),
                    title: String::from("A"),
                    rect: Rect::new(0.0, 0.0, 272.0, 180.0),
                    text: None,
                    subtitle: None,
                    color: None,
                    image_file: Some(String::from("image.png")),
                    image_files: Vec::new(),
                    collapsed: false,
                    model_key: None,
                    image_size: None,
                    generation_count: None,
                    generation_status: None,
                },
                NodeView {
                    id: String::from("b"),
                    type_key: String::from("prompt"),
                    kind: String::from("提示词"),
                    title: String::from("B"),
                    rect: Rect::new(300.0, 0.0, 272.0, 180.0),
                    text: Some(String::from("主题")),
                    subtitle: Some(String::from("主题")),
                    color: None,
                    image_file: None,
                    image_files: Vec::new(),
                    collapsed: false,
                    model_key: None,
                    image_size: None,
                    generation_count: None,
                    generation_status: None,
                },
            ],
            connections: vec![ConnectionView {
                id: String::from("e1"),
                from: String::from("a"),
                to: String::from("b"),
            }],
            viewport: Viewport::new(Point::new(5.0, 6.0), 3.0),
            persisted_viewport: (5.0, 6.0, 3.0),
            session: super::super::model::SessionView::default(),
        };
        let scene = Scene::from_document(&document);
        assert_eq!(scene.nodes.len(), 2);
        assert_eq!(scene.nodes[0].image_file.as_deref(), Some("image.png"));
        assert_eq!(scene.nodes[1].kind, "提示词");
        assert_eq!(scene.nodes[1].text.as_deref(), Some("主题"));
        assert_eq!(scene.connections[0].from, "a");
        assert_eq!(scene.viewport, document.viewport);
    }
}
