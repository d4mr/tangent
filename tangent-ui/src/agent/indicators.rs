//! What the on-screen indicators show for one agent-driven tab.
//!
//! Every value is a fact the endpoint observed: the client's own input
//! commands (cursor), a box the endpoint's observer session read with
//! `DOM.getBoxModel` (the targeted element), and the widget's selection
//! bounds Chromium reported (caret or text selection). Nothing is animated
//! or guessed between facts.
//!
//! CDP speaks CSS pixels of the main frame's viewport; the overlay draws in
//! the view's DIPs. [`Mapping`] converts with the two scale facts the
//! endpoint has: the page zoom `Page.getLayoutMetrics` reported, and the
//! `scale` of the device-metrics override a client set through the
//! endpoint.

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    /// The bounding box of a CDP quad (`[x1,y1,…,x4,y4]`), or `None` for
    /// anything else.
    pub fn of_quad(quad: &Value) -> Option<Rect> {
        let points: Vec<f64> = quad
            .as_array()?
            .iter()
            .map(Value::as_f64)
            .collect::<Option<_>>()?;
        if points.len() != 8 {
            return None;
        }
        let xs = points.iter().step_by(2);
        let ys = points.iter().skip(1).step_by(2);
        let (min_x, max_x) = xs.fold((f64::MAX, f64::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        let (min_y, max_y) = ys.fold((f64::MAX, f64::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        Some(Rect {
            x: min_x,
            y: min_y,
            width: max_x - min_x,
            height: max_y - min_y,
        })
    }
}

/// CSS pixels of the main frame's viewport to the view's DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mapping {
    /// `cssVisualViewport.zoom`: CSS to DIP, page zoom included.
    pub zoom: f64,
    /// The `scale` of the device-metrics override in force, else 1.
    pub emulation_scale: f64,
}

impl Default for Mapping {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            emulation_scale: 1.0,
        }
    }
}

impl Mapping {
    pub fn point(&self, css: Point) -> Point {
        let f = self.zoom * self.emulation_scale;
        Point {
            x: css.x * f,
            y: css.y * f,
        }
    }

    pub fn rect(&self, css: Rect) -> Rect {
        let f = self.zoom * self.emulation_scale;
        Rect {
            x: css.x * f,
            y: css.y * f,
            width: css.width * f,
            height: css.height * f,
        }
    }

    /// The zoom from a `Page.getLayoutMetrics` result, when it has one.
    pub fn zoom_of(metrics: &Value) -> Option<f64> {
        metrics
            .pointer("/cssVisualViewport/zoom")
            .and_then(Value::as_f64)
            .filter(|z| *z > 0.0)
    }

    /// The `scale` a `Emulation.setDeviceMetricsOverride` sets; absent or
    /// zero means none.
    pub fn emulation_scale_of(params: &serde_json::Map<String, Value>) -> f64 {
        params
            .get("scale")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0)
            .unwrap_or(1.0)
    }
}

/// One tab's indicators, in view DIPs, as the overlay draws them.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TabIndicators {
    pub target_id: String,
    /// Where the client last dispatched a mouse or drag event.
    pub cursor: Option<Point>,
    /// The element the client last targeted.
    pub element: Option<Rect>,
    /// The focused widget's caret or text selection.
    pub selection: Option<Rect>,
}

/// The CSS point a root-session input command names, if it is one the
/// cursor follows.
pub fn input_point(method: &str, params: &serde_json::Map<String, Value>) -> Option<Point> {
    if !matches!(
        method,
        "Input.dispatchMouseEvent" | "Input.dispatchDragEvent"
    ) {
        return None;
    }
    Some(Point {
        x: params.get("x")?.as_f64()?,
        y: params.get("y")?.as_f64()?,
    })
}

/// Whether the command picks an element at its point: the press of a click,
/// or a drop.
pub fn targets_point(method: &str, params: &serde_json::Map<String, Value>) -> bool {
    let kind = params.get("type").and_then(Value::as_str);
    matches!(
        (method, kind),
        ("Input.dispatchMouseEvent", Some("mousePressed"))
            | ("Input.dispatchDragEvent", Some("drop"))
    )
}

/// The node a node-addressed command names by `backendNodeId`. Node ids and
/// object ids belong to the client's own session, which the observer cannot
/// resolve; a backend node id is the same in every session.
pub fn targeted_backend_node(method: &str, params: &serde_json::Map<String, Value>) -> Option<u64> {
    if !matches!(
        method,
        "DOM.focus" | "DOM.scrollIntoViewIfNeeded" | "DOM.setFileInputFiles"
    ) {
        return None;
    }
    params.get("backendNodeId")?.as_u64()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn map(v: Value) -> serde_json::Map<String, Value> {
        let Value::Object(m) = v else { panic!() };
        m
    }

    #[test]
    fn css_maps_to_view_dips_through_page_zoom() {
        let m = Mapping {
            zoom: 1.5,
            emulation_scale: 1.0,
        };
        assert_eq!(
            m.point(Point { x: 100.0, y: 40.0 }),
            Point { x: 150.0, y: 60.0 }
        );
        assert_eq!(
            m.rect(Rect {
                x: 10.0,
                y: 20.0,
                width: 30.0,
                height: 40.0
            }),
            Rect {
                x: 15.0,
                y: 30.0,
                width: 45.0,
                height: 60.0
            }
        );
    }

    #[test]
    fn a_device_metrics_override_scale_composes_with_zoom() {
        let scale =
            Mapping::emulation_scale_of(&map(json!({"width": 800, "height": 600, "scale": 0.5})));
        let m = Mapping {
            zoom: 2.0,
            emulation_scale: scale,
        };
        assert_eq!(
            m.point(Point { x: 100.0, y: 100.0 }),
            Point { x: 100.0, y: 100.0 }
        );
        // No scale, or a nonsensical one, is no scaling.
        assert_eq!(
            Mapping::emulation_scale_of(&map(json!({"width": 800}))),
            1.0
        );
        assert_eq!(Mapping::emulation_scale_of(&map(json!({"scale": 0}))), 1.0);
        assert_eq!(Mapping::emulation_scale_of(&map(json!({"scale": -2}))), 1.0);
    }

    #[test]
    fn zoom_is_read_from_layout_metrics() {
        assert_eq!(
            Mapping::zoom_of(&json!({"cssVisualViewport": {"zoom": 1.25}})),
            Some(1.25)
        );
        assert_eq!(Mapping::zoom_of(&json!({"cssVisualViewport": {}})), None);
        assert_eq!(
            Mapping::zoom_of(&json!({"cssVisualViewport": {"zoom": 0}})),
            None
        );
    }

    #[test]
    fn a_quad_becomes_its_bounding_box() {
        let r = Rect::of_quad(&json!([10, 20, 110, 20, 110, 70, 10, 70])).unwrap();
        assert_eq!(
            r,
            Rect {
                x: 10.0,
                y: 20.0,
                width: 100.0,
                height: 50.0
            }
        );
        // Rotated quads are boxed too.
        let r = Rect::of_quad(&json!([50, 0, 100, 50, 50, 100, 0, 50])).unwrap();
        assert_eq!(
            r,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 100.0,
                height: 100.0
            }
        );
        assert_eq!(Rect::of_quad(&json!([1, 2, 3])), None);
        assert_eq!(Rect::of_quad(&json!("nope")), None);
    }

    #[test]
    fn only_mouse_and_drag_input_move_the_cursor() {
        let p = map(json!({"type": "mouseMoved", "x": 5, "y": 6.5}));
        assert_eq!(
            input_point("Input.dispatchMouseEvent", &p),
            Some(Point { x: 5.0, y: 6.5 })
        );
        assert_eq!(
            input_point("Input.dispatchDragEvent", &p),
            Some(Point { x: 5.0, y: 6.5 })
        );
        assert_eq!(input_point("Input.dispatchKeyEvent", &p), None);
        assert_eq!(input_point("Input.dispatchTouchEvent", &p), None);
        assert_eq!(
            input_point("Input.dispatchMouseEvent", &map(json!({"x": 1}))),
            None
        );
    }

    #[test]
    fn presses_and_drops_pick_an_element_moves_do_not() {
        let press = map(json!({"type": "mousePressed", "x": 1, "y": 1}));
        let moved = map(json!({"type": "mouseMoved", "x": 1, "y": 1}));
        let drop = map(json!({"type": "drop", "x": 1, "y": 1}));
        assert!(targets_point("Input.dispatchMouseEvent", &press));
        assert!(!targets_point("Input.dispatchMouseEvent", &moved));
        assert!(targets_point("Input.dispatchDragEvent", &drop));
    }

    #[test]
    fn only_backend_node_ids_cross_sessions() {
        let by_backend = map(json!({"backendNodeId": 42}));
        let by_node = map(json!({"nodeId": 7}));
        assert_eq!(targeted_backend_node("DOM.focus", &by_backend), Some(42));
        assert_eq!(targeted_backend_node("DOM.focus", &by_node), None);
        assert_eq!(targeted_backend_node("DOM.getBoxModel", &by_backend), None);
    }
}
