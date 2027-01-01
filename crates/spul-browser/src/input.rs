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
//! Wheel input goes to the innermost frame under it that can scroll that
//! way, and to the top when none can: a wheel sent into a frame that cannot
//! scroll does not scroll the page around it, and from the top it does. Sent
//! to the top over a frame of another site that can scroll, Firefox scrolls
//! the page around the frame instead.
//!
//! While the button is down, pointer input stays with the frame that got the
//! press, wherever its points are. From a frame, that page hears the moves and
//! the release wherever they are, but Firefox takes no point outside the frame
//! and Chrome none above or left of it. From
//! the top, over a frame, the browser says who hears them: as with a person's
//! mouse that can be the frame alone, unless the page captured the pointer. So
//! does a batch with several points,
//! as each is moved by the same offset, and scaled alike, as its first. A frame
//! that a transform or `zoom` makes larger or smaller is supported; one that is
//! turned or skewed is not.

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

/// The frame under a point: its window, where its content box starts, how
/// many of this document's pixels one of the frame's takes and whether its
/// page may scroll, or null if the point is not over a frame.
const FRAME_AT: &str = r#"(x, y) => {
  let el = document.elementFromPoint(x, y);
  while (el?.shadowRoot) {
    const inner = el.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === el) break;
    el = inner;
  }
  if (!el || (el.localName !== "iframe" && el.localName !== "frame") || !el.contentWindow) {
    return null;
  }
  const box = el.getBoundingClientRect();
  const style = getComputedStyle(el);
  // offsetWidth is rounded.
  const scale = Math.abs(box.width - el.offsetWidth) < 1 ? 1 : box.width / el.offsetWidth || 1;
  return [
    el.contentWindow,
    box.left + (el.clientLeft + parseFloat(style.paddingLeft)) * scale,
    box.top + (el.clientTop + parseFloat(style.paddingTop)) * scale,
    scale,
    !["no", "off", "noscroll"].includes(el.getAttribute("scrolling")?.toLowerCase()),
  ];
}"#;

/// Whether a wheel turned at a point by so much scrolls anything of this
/// document, whose frame may keep the page itself from scrolling.
const SCROLLS_AT: &str = r#"(x, y, dx, dy, may) => {
  let el = document.elementFromPoint(x, y);
  while (el?.shadowRoot) {
    const inner = el.shadowRoot.elementFromPoint(x, y);
    if (!inner || inner === el) break;
    el = inner;
  }
  // A frame that loads has no root element for a moment.
  if (!document.documentElement) return false;
  const page = document.scrollingElement;
  const room = (by, at, most) => (by > 0 ? at < most - 1 : by < 0 && at > 0);
  // What the body says goes for the page, unless the root element says it.
  const root = getComputedStyle(document.documentElement);
  const says = root.overflowX === "visible" && root.overflowY === "visible" && document.body;
  const can = (el) => {
    const style = el !== page ? getComputedStyle(el) : says ? getComputedStyle(says) : root;
    const takes = (overflow) =>
      el === page
        ? overflow !== "hidden" && overflow !== "clip"
        : overflow === "auto" || overflow === "scroll";
    return (
      (takes(style.overflowY) && room(dy, el.scrollTop, el.scrollHeight - el.clientHeight)) ||
      (takes(style.overflowX) && room(dx, Math.abs(el.scrollLeft), el.scrollWidth - el.clientWidth))
    );
  };
  for (; el; el = el.assignedSlot ?? el.parentElement ?? el.getRootNode().host) {
    if (el !== page && can(el)) return true;
  }
  return !!may && !!page && can(page);
}"#;

/// The frame that holds focus, or null if focus is in this document.
const FOCUSED_FRAME: &str = r#"() => {
  let el = document.activeElement;
  while (el?.shadowRoot?.activeElement) el = el.shadowRoot.activeElement;
  if (!el || (el.localName !== "iframe" && el.localName !== "frame") || !el.contentWindow) {
    return null;
  }
  return [el.contentWindow, 0, 0, 1, true];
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
    /// The innermost frame under a point that can scroll by so much.
    Wheel { at: (f64, f64), by: (f64, f64) },
    /// The top-level context.
    Top,
}

/// Pointer input goes where its first viewport point is, or with no point,
/// where the pointer already is; key input goes where focus is; a wheel goes
/// where it scrolls something; anything else stays at the top.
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
        sources
            .iter()
            .filter(|s| s["type"] == "wheel")
            .flat_map(|s| s["actions"].as_array().into_iter().flatten())
            .find_map(turn)
            .unwrap_or(Aim::Top)
    }
}

/// Where a wheel turns, and by how much, if the step is one that does.
fn turn(step: &Value) -> Option<Aim> {
    if step["type"] != "scroll" || !from_viewport(step) {
        return None;
    }
    Some(Aim::Wheel {
        at: (step["x"].as_f64()?, step["y"].as_f64()?),
        by: (step["deltaX"].as_f64()?, step["deltaY"].as_f64()?),
    })
}

/// Whether a step's point is one of the viewport.
fn from_viewport(step: &Value) -> bool {
    step["origin"].is_null() || step["origin"] == "viewport"
}

/// The viewport point a pointer move aims at, if it has one.
fn viewport_point(step: &Value) -> Option<(f64, f64)> {
    if step["type"] != "pointerMove" || !from_viewport(step) {
        return None;
    }
    Some((step["x"].as_f64()?, step["y"].as_f64()?))
}

/// Where a frame's content box is in the top document's viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    left: f64,
    top: f64,
    /// How many of the viewport's pixels one of the frame's takes.
    scale: f64,
}

impl Default for Place {
    fn default() -> Self {
        Place::TOP
    }
}

impl Place {
    /// The top document itself.
    const TOP: Place = Place {
        left: 0.0,
        top: 0.0,
        scale: 1.0,
    };

    /// The place of a frame that is at `inner` in this one.
    fn then(self, inner: Place) -> Place {
        Place {
            left: self.left + inner.left * self.scale,
            top: self.top + inner.top * self.scale,
            scale: self.scale * inner.scale,
        }
    }

    /// A point of the viewport, in the frame's own coordinates.
    fn enter(self, (x, y): (f64, f64)) -> (f64, f64) {
        ((x - self.left) / self.scale, (y - self.top) / self.scale)
    }
}

/// Moves every viewport point in `actions` into the coordinates of a frame,
/// and how far a wheel turns with it.
fn shift(actions: &mut Value, place: Place) {
    let sources = actions.as_array_mut().into_iter().flatten();
    for source in sources {
        for step in source["actions"].as_array_mut().into_iter().flatten() {
            if let Some(point) = viewport_point(step) {
                let (x, y) = place.enter(point);
                step["x"] = json!(x);
                step["y"] = json!(y);
            } else if let Some(Aim::Wheel { at, by }) = turn(step) {
                // The wheel takes whole pixels.
                let (x, y) = place.enter(at);
                step["x"] = json!(x.floor() as i64);
                step["y"] = json!(y.floor() as i64);
                step["deltaX"] = json!((by.0 / place.scale).round() as i64);
                step["deltaY"] = json!((by.1 / place.scale).round() as i64);
            }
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
type Spot = (Option<String>, Place);

/// Where input goes in one top-level context, remembering which frame the
/// pointer is in.
#[derive(Debug)]
pub(crate) struct Router {
    /// The frame the pointer was last moved into.
    pointer: Mutex<Spot>,
    /// Where the button went down, until it is up.
    held: Mutex<Option<Spot>>,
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
        *lock(&self.pointer) = Spot::default();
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

    /// Whether a point of the viewport is neither above nor left of the frame
    /// that the pointer is in.
    pub(crate) fn below_start(&self, point: (f64, f64)) -> bool {
        let (x, y) = lock(&self.pointer).1.enter(point);
        x >= 0.0 && y >= 0.0
    }

    /// Whether these actions were to release a button that a frame holds.
    pub(crate) fn left_held(&self, actions: &Value) -> bool {
        let held = lock(&self.held);
        leaves_down(actions) == Some(false) && matches!(&*held, Some((Some(_), _)))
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
        let to = |(frame, _): Spot| frame.unwrap_or_else(|| top.to_owned());
        match aim(&actions) {
            Aim::Top => Ok((top.to_owned(), actions)),
            _ if !self.any_frames() => Ok((top.to_owned(), actions)),
            Aim::Pointer => Ok((to(lock(&self.pointer).clone()), actions)),
            aim @ Aim::Point(..) => {
                let held = lock(&self.held).clone();
                let spot = match held {
                    Some(held) => held,
                    None => {
                        let spot = find(bidi, top, aim).await?;
                        *lock(&self.pointer) = spot.clone();
                        spot
                    }
                };
                shift(&mut actions, spot.1);
                Ok((to(spot), actions))
            }
            aim @ (Aim::Focus | Aim::Wheel { .. }) => {
                let spot = find(bidi, top, aim).await?;
                shift(&mut actions, spot.1);
                Ok((to(spot), actions))
            }
        }
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|e| e.into_inner())
}

/// Looks up the frame `aim` names, starting from `top`.
async fn find(bidi: &BidiClient, top: &str, aim: Aim) -> ToolResult<Spot> {
    let mut context = top.to_owned();
    let mut place = Place::TOP;
    // Whether the frame lets its page scroll.
    let mut may_scroll = true;
    // The innermost document so far that a wheel scrolls.
    let mut scrolls = None;
    for _ in 0..MAX_DEPTH {
        let (function, arguments) = match aim {
            Aim::Point(x, y) | Aim::Wheel { at: (x, y), .. } => {
                let (x, y) = place.enter((x, y));
                (FRAME_AT, vec![x, y])
            }
            _ => (FOCUSED_FRAME, vec![]),
        };
        if let Aim::Wheel { by, .. } = aim {
            let by = [
                by.0 / place.scale,
                by.1 / place.scale,
                f64::from(u8::from(may_scroll)),
            ];
            let turned = [&arguments[..], &by].concat();
            // The top gets what no frame takes, whether it scrolls or not.
            if context != top
                && ask(bidi, &context, SCROLLS_AT, &turned).await?["value"] == json!(true)
            {
                scrolls = Some((context.clone(), place));
            }
        }
        let value = ask(bidi, &context, function, &arguments).await?;
        if value["type"] != "array" {
            break;
        }
        let Some((child, inner, scrolls)) = frame_of(&value) else {
            return Err(internal(format!("bad frame for input: {value}")));
        };
        context = child;
        may_scroll = scrolls;
        place = place.then(inner);
    }
    if let Aim::Wheel { .. } = aim {
        (context, place) = scrolls.unwrap_or_else(|| (top.to_owned(), Place::TOP));
    }
    Ok(((context != top).then_some(context), place))
}

/// Calls a routing script in a context.
async fn ask(
    bidi: &BidiClient,
    context: &str,
    function: &str,
    numbers: &[f64],
) -> ToolResult<Value> {
    let arguments: Vec<Value> = numbers
        .iter()
        .map(|n| json!({"type": "number", "value": n}))
        .collect();
    let mut result = bidi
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
    Ok(result["result"].take())
}

/// The frame a routing script answered with: its context, its place in the
/// document that was asked, and whether its page may scroll.
fn frame_of(value: &Value) -> Option<(String, Place, bool)> {
    let [window, left, top, scale, scrolls] = value["value"].as_array()?.as_slice() else {
        return None;
    };
    let number = |v| remote_value_to_json(v).as_f64();
    Some((
        window["value"]["context"].as_str()?.to_owned(),
        Place {
            left: number(left)?,
            top: number(top)?,
            scale: number(scale)?,
        },
        scrolls["value"].as_bool()?,
    ))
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
    fn a_wheel_aims_at_what_it_scrolls() {
        let wheel = json!([{
            "type": "wheel", "id": "wheel",
            "actions": [{"type": "scroll", "x": 10, "y": 20, "deltaX": 0, "deltaY": 100}]
        }]);
        assert_eq!(
            aim(&wheel),
            Aim::Wheel {
                at: (10.0, 20.0),
                by: (0.0, 100.0)
            }
        );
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
    fn shifting_moves_only_viewport_points() {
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
                "actions": [
                    {"type": "scroll", "x": 50, "y": 60, "deltaX": 0, "deltaY": 10},
                    {"type": "scroll", "x": 1, "y": 1, "deltaX": 0, "deltaY": 1, "origin": {"type": "element"}}
                ]
            }
        ]);
        let place = Place {
            left: 42.0,
            top: 52.0,
            scale: 2.0,
        };
        shift(&mut actions, place);
        let steps = &actions[0]["actions"];
        let at = |i: usize| (steps[i]["x"].clone(), steps[i]["y"].clone());
        assert_eq!(at(0), (json!(4.0), json!(4.0)));
        assert_eq!(at(1), (json!(5), json!(5)));
        assert_eq!(at(2), (json!(14.0), json!(14.0)));
        assert_eq!(steps[3], json!({"type": "pointerDown", "button": 0}));
        let turns = &actions[1]["actions"];
        assert_eq!(turns[0]["x"], json!(4));
        assert_eq!(turns[0]["deltaY"], json!(5));
        assert_eq!(turns[1]["x"], json!(1));
    }

    #[test]
    fn a_frame_in_a_scaled_frame_is_scaled_too() {
        let outer = Place {
            left: 10.0,
            top: 20.0,
            scale: 0.5,
        };
        let inner = Place {
            left: 4.0,
            top: 6.0,
            scale: 2.0,
        };
        let place = outer.then(inner);
        assert_eq!(place.enter((12.0, 23.0)), (0.0, 0.0));
        assert_eq!(place.enter((15.0, 23.0)), (3.0, 0.0));
    }
}
