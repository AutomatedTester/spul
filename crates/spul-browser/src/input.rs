//! Routing input to the frame it is meant for.
//!
//! A cross-origin frame runs in its own process, and `input.performActions`
//! sent to the top-level context does not reliably reach it. In Firefox a
//! click aimed inside the frame lands on the top document, and keys typed
//! while a field in the frame has focus go nowhere. In Chrome on macOS a
//! click sometimes lands on the top document, or only its press does, so
//! the release never comes. Sent to the frame's own browsing context, with
//! points relative to that frame, input arrives in both. So Spul sends
//! pointer input to the innermost frame under the first point the actions
//! aim at, and pointer input with no point of its own (a press after a
//! move) to the frame the pointer was last moved into. Key input goes to
//! the innermost frame that holds focus (issue #46).
//!
//! Wheel input stays at the top: a wheel sent into a frame that cannot
//! scroll does not scroll the page around it, and from the top it does.
//! While the button is down, pointer input stays with the frame that got the
//! press, wherever its points are: the page that a person drags in hears the
//! moves and the release over any frame. So does a batch with several points,
//! as each is moved by the same offset as its first. Transformed or zoomed
//! frames are not supported, as their points are not scaled.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, MutexGuard,
};

use serde_json::{json, Value};
use spul_protocol::tool::ToolResult;
use tokio::sync::mpsc;

use crate::{
    bidi::{BidiClient, BidiEvent},
    browser::{internal, remote_value_to_json, user_context_of, CONTEXT_CREATED},
};

/// The sandbox the routing scripts run in, out of the page's reach.
const SANDBOX: &str = "spul-input";

/// How many frames deep routing looks before it stops.
const MAX_DEPTH: usize = 16;

/// The frame under a point: its window and where its content box starts,
/// or null if the point is not over a frame.
const FRAME_AT: &str = r#"(x, y) => {
  const el = document.elementFromPoint(x, y);
  if (!el || (el.localName !== "iframe" && el.localName !== "frame") || !el.contentWindow) {
    return null;
  }
  const box = el.getBoundingClientRect();
  const style = getComputedStyle(el);
  return [
    el.contentWindow,
    box.left + el.clientLeft + parseFloat(style.paddingLeft),
    box.top + el.clientTop + parseFloat(style.paddingTop),
  ];
}"#;

/// The frame that holds focus, or null if focus is in this document.
const FOCUSED_FRAME: &str = r#"() => {
  const el = document.activeElement;
  if (!el || (el.localName !== "iframe" && el.localName !== "frame") || !el.contentWindow) {
    return null;
  }
  return [el.contentWindow, 0, 0];
}"#;

/// What decides where a batch of input goes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Aim {
    /// The frame under this viewport point.
    Point(f64, f64),
    /// The frame the pointer was last moved into.
    Pointer,
    /// The frame that holds focus.
    Focus,
    /// The top-level context.
    Top,
}

/// Pointer input goes where its first viewport point is, or with no point,
/// where the pointer already is; key input goes where focus is; anything
/// else, wheel input included, stays at the top.
fn aim(actions: &Value) -> Aim {
    let sources = actions.as_array().map(Vec::as_slice).unwrap_or_default();
    let mut any_pointer = false;
    for source in sources.iter().filter(|s| s["type"] == "pointer") {
        any_pointer = true;
        let steps = source["actions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if let Some((x, y)) = steps.iter().find_map(viewport_point) {
            return Aim::Point(x, y);
        }
    }
    if any_pointer {
        Aim::Pointer
    } else if sources.iter().any(|s| s["type"] == "key") {
        Aim::Focus
    } else {
        Aim::Top
    }
}

/// The viewport point a pointer move aims at, if it has one.
fn viewport_point(step: &Value) -> Option<(f64, f64)> {
    if step["type"] != "pointerMove" {
        return None;
    }
    if !(step["origin"].is_null() || step["origin"] == "viewport") {
        return None;
    }
    Some((step["x"].as_f64()?, step["y"].as_f64()?))
}

/// Moves every pointer's viewport points in `actions` by `-offset`, into
/// the coordinates of a frame whose content box starts at `offset`.
fn shift(actions: &mut Value, (dx, dy): (f64, f64)) {
    let Some(sources) = actions.as_array_mut() else {
        return;
    };
    for source in sources.iter_mut().filter(|s| s["type"] == "pointer") {
        let Some(steps) = source["actions"].as_array_mut() else {
            continue;
        };
        for step in steps {
            let Some((x, y)) = viewport_point(step) else {
                continue;
            };
            step["x"] = json!(x - dx);
            step["y"] = json!(y - dy);
        }
    }
}

/// Whether the batch leaves the button down, or `None` if it does not touch it.
fn leaves_down(actions: &Value) -> Option<bool> {
    let sources = actions.as_array().map(Vec::as_slice).unwrap_or_default();
    let pointers = sources.iter().filter(|s| s["type"] == "pointer");
    let steps = pointers.filter_map(|s| s["actions"].as_array()).flatten();
    steps
        .filter_map(|step| match step["type"].as_str() {
            Some("pointerDown") => Some(true),
            Some("pointerUp") => Some(false),
            _ => None,
        })
        .next_back()
}

/// A frame, or the top with no name, and where its content box starts.
type Place = (Option<String>, (f64, f64));

/// Where input goes in one top-level context, remembering which frame the
/// pointer is in.
#[derive(Debug)]
pub(crate) struct Router {
    /// The frame the pointer was last moved into.
    pointer: Mutex<Place>,
    /// Where the button went down, until it is up.
    held: Mutex<Option<Place>>,
    /// The frames made since this was last asked.
    made: Mutex<mpsc::UnboundedReceiver<BidiEvent>>,
    /// Whether any was made before that.
    frames: AtomicBool,
}

impl Router {
    /// A router for a session in `user_context`, made before the session
    /// subscribes to [`CONTEXT_CREATED`].
    pub(crate) fn of(bidi: &BidiClient, user_context: &str) -> Self {
        let user_context = user_context.to_owned();
        let made = bidi.events_where(move |e| {
            e.method == CONTEXT_CREATED
                && !e.params["parent"].is_null()
                && user_context_of(&e.params) == user_context
        });
        Router {
            pointer: Mutex::default(),
            held: Mutex::default(),
            made: Mutex::new(made),
            frames: AtomicBool::new(false),
        }
    }

    /// Whether the session has ever had a frame. One that has not is not
    /// asked where its frames are, which saves a round trip for each input.
    /// The browser tells of a frame before it answers anything asked after
    /// the frame was made, so a frame that a tree or a hit-test has seen is
    /// known here.
    fn any_frames(&self) -> bool {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        while made.try_recv().is_ok() {
            self.frames.store(true, Ordering::Relaxed);
        }
        self.frames.load(Ordering::Relaxed)
    }

    /// Forgets the pointer's frame, as when the top document is replaced.
    pub(crate) fn reset(&self) {
        *lock(&self.pointer) = Place::default();
    }

    /// Whether the button is down.
    pub(crate) fn button_down(&self) -> bool {
        lock(&self.held).is_some()
    }

    /// Notes that these actions are about to be sent, before they are: the
    /// button can be down even if nobody waits for the answer.
    pub(crate) fn sending(&self, actions: &Value) {
        if leaves_down(actions) == Some(true) {
            *lock(&self.held) = Some(lock(&self.pointer).clone());
        }
    }

    /// Notes that these actions are over. One that failed to release the
    /// button had no page left to release it on.
    pub(crate) fn sent(&self, actions: &Value) {
        if leaves_down(actions) == Some(false) {
            *lock(&self.held) = None;
        }
    }

    /// The context `actions` should be sent to, starting from `top`, with
    /// their points moved into that context's coordinates.
    pub(crate) async fn route(
        &self,
        bidi: &BidiClient,
        top: &str,
        mut actions: Value,
    ) -> ToolResult<(String, Value)> {
        let to = |(frame, _): Place| frame.unwrap_or_else(|| top.to_owned());
        match aim(&actions) {
            Aim::Top => Ok((top.to_owned(), actions)),
            _ if !self.any_frames() => Ok((top.to_owned(), actions)),
            Aim::Pointer => Ok((to(lock(&self.pointer).clone()), actions)),
            aim @ Aim::Point(..) => {
                let held = lock(&self.held).clone();
                let place = match held {
                    Some(held) => held,
                    None => {
                        let place = find(bidi, top, aim).await?;
                        *lock(&self.pointer) = place.clone();
                        place
                    }
                };
                shift(&mut actions, place.1);
                Ok((to(place), actions))
            }
            aim @ Aim::Focus => Ok((to(find(bidi, top, aim).await?), actions)),
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

/// Looks up the frame `aim` names, starting from `top`.
async fn find(bidi: &BidiClient, top: &str, aim: Aim) -> ToolResult<Place> {
    let mut context = top.to_owned();
    let (mut x, mut y) = match aim {
        Aim::Point(x, y) => (x, y),
        _ => (0.0, 0.0),
    };
    let (mut dx, mut dy) = (0.0, 0.0);
    for _ in 0..MAX_DEPTH {
        let (function, arguments) = match aim {
            Aim::Point(..) => (
                FRAME_AT,
                json!([{"type": "number", "value": x}, {"type": "number", "value": y}]),
            ),
            _ => (FOCUSED_FRAME, json!([])),
        };
        let result = bidi
            .command(
                "script.callFunction",
                json!({
                    "functionDeclaration": function,
                    "arguments": arguments,
                    "target": {"context": context, "sandbox": SANDBOX},
                    "awaitPromise": false,
                }),
            )
            .await?;
        if result["type"] == "exception" {
            return Err(internal(format!(
                "could not find the frame for input: {}",
                result["exceptionDetails"]["text"]
            )));
        }
        let value = &result["result"];
        if value["type"] != "array" {
            break;
        }
        let parts = value["value"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let [window, left, top] = parts else {
            return Err(internal(format!("bad frame for input: {value}")));
        };
        let (Some(child), Some(left), Some(top)) = (
            window["value"]["context"].as_str(),
            remote_value_to_json(left).as_f64(),
            remote_value_to_json(top).as_f64(),
        ) else {
            return Err(internal(format!("bad frame for input: {value}")));
        };
        context = child.to_owned();
        x -= left;
        y -= top;
        dx += left;
        dy += top;
    }
    Ok(((context != top).then_some(context), (dx, dy)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(x: f64, y: f64) -> Value {
        json!([{
            "type": "pointer", "id": "mouse",
            "actions": [
                {"type": "pointerMove", "x": x, "y": y},
                {"type": "pointerDown", "button": 0},
                {"type": "pointerUp", "button": 0}
            ]
        }])
    }

    #[test]
    fn a_pointer_aims_at_its_first_viewport_point() {
        assert_eq!(aim(&click(3.0, 4.5)), Aim::Point(3.0, 4.5));
    }

    #[test]
    fn a_press_with_no_point_aims_where_the_pointer_is() {
        let press = json!([{
            "type": "pointer", "id": "mouse",
            "actions": [{"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}]
        }]);
        assert_eq!(aim(&press), Aim::Pointer);
    }

    #[test]
    fn a_batch_says_whether_it_leaves_the_button_down() {
        let of = |steps: Value| leaves_down(&json!([{"type": "pointer", "actions": steps}]));
        let (down, up) = (json!({"type": "pointerDown"}), json!({"type": "pointerUp"}));
        assert_eq!(leaves_down(&click(3.0, 4.5)), Some(false));
        assert_eq!(of(json!([down])), Some(true));
        assert_eq!(of(json!([up, down])), Some(true));
        assert_eq!(of(json!([{"type": "pointerMove", "x": 1, "y": 1}])), None);
    }

    #[test]
    fn a_wheel_stays_at_the_top() {
        let wheel = json!([{
            "type": "wheel", "id": "wheel",
            "actions": [{"type": "scroll", "x": 10, "y": 20, "deltaX": 0, "deltaY": 100}]
        }]);
        assert_eq!(aim(&wheel), Aim::Top);
    }

    #[test]
    fn keys_aim_at_focus() {
        let keys =
            json!([{"type": "key", "id": "k", "actions": [{"type": "keyDown", "value": "a"}]}]);
        assert_eq!(aim(&keys), Aim::Focus);
    }

    #[test]
    fn a_move_from_an_element_or_the_pointer_is_not_a_viewport_point() {
        let moves = json!([{
            "type": "pointer", "id": "mouse",
            "actions": [
                {"type": "pointerMove", "x": 1, "y": 1, "origin": "pointer"},
                {"type": "pointerMove", "x": 1, "y": 1, "origin": {"type": "element"}},
                {"type": "pause", "duration": 0}
            ]
        }]);
        assert_eq!(aim(&moves), Aim::Pointer);
    }

    #[test]
    fn shifting_moves_only_pointer_viewport_points() {
        let mut actions = json!([
            {
                "type": "pointer", "id": "mouse",
                "actions": [
                    {"type": "pointerMove", "x": 50, "y": 60},
                    {"type": "pointerMove", "x": 5, "y": 5, "origin": "pointer"},
                    {"type": "pointerMove", "x": 70, "y": 80, "origin": "viewport"},
                    {"type": "pointerDown", "button": 0}
                ]
            },
            {
                "type": "wheel", "id": "wheel",
                "actions": [{"type": "scroll", "x": 50, "y": 60, "deltaX": 0, "deltaY": 1}]
            }
        ]);
        shift(&mut actions, (42.0, 52.0));
        let steps = &actions[0]["actions"];
        let at = |i: usize| (steps[i]["x"].clone(), steps[i]["y"].clone());
        assert_eq!(at(0), (json!(8.0), json!(8.0)));
        assert_eq!(at(1), (json!(5), json!(5)));
        assert_eq!(at(2), (json!(28.0), json!(28.0)));
        assert_eq!(steps[3], json!({"type": "pointerDown", "button": 0}));
        assert_eq!(actions[1]["actions"][0]["x"], json!(50));
    }
}
