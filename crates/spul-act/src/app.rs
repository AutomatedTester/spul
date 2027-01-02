//! The app as actions, settling and the clock drive it, wherever it runs.
//!
//! [`App`] is what a platform has to offer: a probe that answers and
//! reports, and [`Input`] by what it is for. How a press or a text gets to
//! the app is the platform's: every [`BrowserSession`] is an [`App`] that
//! sends WebDriver input.

use std::{path::PathBuf, time::Duration};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_browser::{BrowserSession, FileDialog, Prompted};
use spul_protocol::{
    protocol::{Answer, Button, ProbeMessage},
    tool::{ToolError, ToolResult},
};

use crate::{keys::modifier, select_all::SELECT_ALL_MODIFIER, tap::Tap};

/// One input to the app. Points are in the tree's coordinates.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// Get ready to press at `at`: a mouse moves there, and may change the
    /// app by it. A platform with no pointer to move does nothing.
    Aim { at: (f64, f64) },
    /// Rest the pointer at `at`, as the whole of the input. A platform with
    /// no pointer has to refuse it.
    Hover { at: (f64, f64) },
    /// Press and release at `at`, the point last aimed at.
    Press { at: (f64, f64) },
    /// Press and release there in another way: twice, with the other button,
    /// or with keys held down. A platform that has no such press has to
    /// refuse it.
    Tap { at: (f64, f64), how: Tap },
    /// Press at `at`, the point last aimed at, and hold it down to drag.
    Hold { at: (f64, f64) },
    /// Move what is held to `to`.
    Carry { to: (f64, f64) },
    /// Release what is held, where it is.
    LetGo,
    /// Replace the text of the field that has the focus.
    ReplaceText { text: String },
    /// Press and release these keys, one after the other, each as WebDriver
    /// writes it. Only an app whose probe asks for keys gets any.
    Keys { keys: Vec<String> },
    /// Hold these keys down one after the other, each as WebDriver writes it,
    /// and release them in reverse: a key, after its modifiers. It goes to
    /// whatever has the focus.
    Chord { keys: Vec<String> },
    /// Scroll what is under `at` to bring what is `by` away from it there, or
    /// as near as one turn or swipe can. The pipeline looks again, and asks
    /// for the rest.
    Scroll { at: (f64, f64), by: (f64, f64) },
}

/// A running app, on any platform.
///
/// Its probe takes the commands `mark`, and with a virtual clock `clock.now`
/// and `clock.advance` (`spec/probe.md`). What ends a wait is in what it
/// reports. For each input, `mark` and advance it first sends a `busy` whose
/// only reason is `input` (`clock` for an advance), before any work that came
/// of it, and an `idle` once that work is done.
#[async_trait]
pub trait App: Send + Sync {
    /// Sends a command to the app's probe and returns its reply.
    async fn probe_call(&self, command: Value) -> ToolResult<Value>;
    /// Sends a command to the probe of every frame inside the app, one reply
    /// each. By default there are none.
    async fn probe_call_frames(&self, _command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        Ok(Vec::new())
    }
    /// Sends a command to the probe of one frame, named as the tree source
    /// names it in [`Place::frame`](spul_semantic::Place::frame).
    /// `None` if no probe is there any more.
    async fn probe_call_frame(&self, _frame: &str, _command: Value) -> ToolResult<Option<Value>> {
        Err(ToolError::NotImplemented("a frame's probe"))
    }
    /// Names the document a frame shows, as [`document`](Self::document) does
    /// the app's. `None` if the frame is gone.
    async fn frame_document(&self, _frame: &str) -> ToolResult<Option<String>> {
        Err(ToolError::NotImplemented("a frame's document"))
    }
    /// The next message the probe sent, with the document that sent it, named
    /// as [`document`](Self::document) does. Dropping the future must not
    /// lose one. An app that names its documents has to name them here too:
    /// it is how an input that landed on another one is found out.
    async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)>;
    /// Like [`next_probe_message_from`](Self::next_probe_message_from), the
    /// message alone.
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        Ok(self.next_probe_message_from().await?.1)
    }
    /// Names the document the app shows, where one can take another's place
    /// with a tree of its own; the tree source names it the same in
    /// [`Look::document`](spul_semantic::Look::document). By default `None`:
    /// there is only ever one, or the platform cannot tell.
    async fn document(&self) -> ToolResult<Option<String>> {
        Ok(None)
    }
    /// Brings the app to where a person can use it, if something hides it,
    /// and says whether it had to.
    async fn show(&self) -> ToolResult<bool>;
    /// The language of the browser that shows the app, or `None` if none does:
    /// see [`BrowserSession::language`].
    async fn language(&self) -> ToolResult<Option<String>> {
        Ok(None)
    }
    /// Sends one input. An input the platform has not is a tool error.
    async fn input(&self, input: Input) -> ToolResult<()>;
    /// Whether a [`Hold`](Input::Hold) was not let go, as when its action was
    /// cancelled.
    fn button_down(&self) -> bool {
        false
    }
    /// Whether what is pressed in a frame, where the mouse is, can be dragged
    /// out of it to this point.
    fn drags_out_to(&self, _to: (f64, f64)) -> bool {
        true
    }
    /// The next dialog for picking files that the app opened, one it opened
    /// before this was asked too, or `None` if none does `within` that time.
    async fn file_dialog(&self, _within: Duration) -> ToolResult<Option<FileDialog>> {
        Err(ToolError::NotImplemented("uploads"))
    }
    /// Picks files in that dialog, by their absolute paths. The probe marks
    /// nothing for it.
    async fn pick_files(&self, _dialog: &FileDialog, _files: &[PathBuf]) -> ToolResult<()> {
        Err(ToolError::NotImplemented("uploads"))
    }
    /// Answers each question that the app asks in a dialog of the browser's own
    /// from now on, in order, until [`prompted`](Self::prompted) is asked.
    fn answer_prompts(&self, _answers: Vec<Answer>) -> ToolResult<()> {
        Err(ToolError::NotImplemented("answers to a browser's dialogs"))
    }
    /// The questions since, and how many answers are left.
    fn prompted(&self) -> Prompted {
        Prompted::default()
    }
    /// How many `input` marks the probe makes for this input, asked only of
    /// those it marks: a press, a text or a scroll. With fewer than it makes,
    /// the wait can end before the input has: a text typed key by key, each
    /// marked, has as many as keys.
    fn marks(&self, input: &Input) -> usize;
}

#[async_trait]
impl<B: BrowserSession> App for B {
    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        BrowserSession::probe_call(self, command).await
    }
    async fn probe_call_frames(&self, command: Value) -> ToolResult<Vec<ToolResult<Value>>> {
        BrowserSession::probe_call_frames(self, command).await
    }
    async fn probe_call_frame(&self, frame: &str, command: Value) -> ToolResult<Option<Value>> {
        BrowserSession::probe_call_frame(self, frame, command).await
    }
    async fn frame_document(&self, frame: &str) -> ToolResult<Option<String>> {
        BrowserSession::frame_document(self, frame).await
    }
    async fn next_probe_message(&self) -> ToolResult<ProbeMessage> {
        BrowserSession::next_probe_message(self).await
    }
    async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
        BrowserSession::next_probe_message_from(self).await
    }
    async fn document(&self) -> ToolResult<Option<String>> {
        BrowserSession::document(self).await
    }
    async fn show(&self) -> ToolResult<bool> {
        BrowserSession::show(self).await
    }
    fn button_down(&self) -> bool {
        BrowserSession::button_down(self)
    }
    fn drags_out_to(&self, to: (f64, f64)) -> bool {
        BrowserSession::drags_out_to(self, to)
    }
    async fn language(&self) -> ToolResult<Option<String>> {
        BrowserSession::language(self).await
    }
    async fn input(&self, input: Input) -> ToolResult<()> {
        match (&input, self.touch()) {
            // A finger is nowhere until it touches.
            (Input::Aim { .. }, true) => Ok(()),
            (Input::Press { at }, true) => self.perform_input(finger(*at)).await,
            (Input::Tap { .. }, true) => Err(ToolError::NotImplemented(
                "a right click, a double click or a click with a key held, on a device with touch,",
            )),
            _ => self.perform_input(webdriver_input(&input)).await,
        }
    }
    async fn file_dialog(&self, within: Duration) -> ToolResult<Option<FileDialog>> {
        BrowserSession::file_dialog(self, within).await
    }
    async fn pick_files(&self, dialog: &FileDialog, files: &[PathBuf]) -> ToolResult<()> {
        BrowserSession::pick_files(self, dialog, files).await
    }
    fn answer_prompts(&self, answers: Vec<Answer>) -> ToolResult<()> {
        BrowserSession::answer_prompts(self, answers)
    }
    fn prompted(&self) -> Prompted {
        BrowserSession::prompted(self)
    }
    /// The web probe marks each key that goes down.
    fn marks(&self, input: &Input) -> usize {
        match input {
            Input::ReplaceText { text } => {
                let keys = replace_keys(text);
                keys.iter().filter(|k| k["type"] == "keyDown").count()
            }
            Input::Keys { keys } | Input::Chord { keys } => keys.len(),
            Input::Tap { how, .. } => how.holding.len() + how.presses(),
            // The page marks no move and no release.
            Input::Carry { .. } | Input::LetGo => 0,
            _ => 1,
        }
    }
}

/// The BiDi `input.performActions` payload for an input.
fn webdriver_input(input: &Input) -> Value {
    match input {
        Input::Aim { at: (x, y) } | Input::Hover { at: (x, y) } => {
            pointer(vec![json!({"type": "pointerMove", "x": x, "y": y})])
        }
        // The mouse is there: it was aimed.
        Input::Press { .. } => pointer(vec![
            json!({"type": "pointerDown", "button": 0}),
            json!({"type": "pointerUp", "button": 0}),
        ]),
        Input::Tap { how, .. } => tap(how),
        Input::Hold { .. } => pointer(vec![json!({"type": "pointerDown", "button": 0})]),
        Input::Carry { to: (x, y) } => {
            pointer(vec![json!({"type": "pointerMove", "x": x, "y": y})])
        }
        Input::LetGo => pointer(vec![json!({"type": "pointerUp", "button": 0})]),
        Input::ReplaceText { text } => {
            json!([{"type": "key", "id": "spul-keyboard", "actions": replace_keys(text)}])
        }
        Input::Keys { keys } => {
            let presses = keys.iter().flat_map(|key| {
                ["keyDown", "keyUp"].map(|which| json!({"type": which, "value": key}))
            });
            json!([{"type": "key", "id": "spul-keyboard", "actions": presses.collect::<Vec<_>>()}])
        }
        Input::Chord { keys } => {
            let down = keys.iter().map(|k| json!({"type": "keyDown", "value": k}));
            let up = keys.iter().rev();
            let up = up.map(|k| json!({"type": "keyUp", "value": k}));
            json!([{"type": "key", "id": "spul-keyboard", "actions": down.chain(up).collect::<Vec<_>>()}])
        }
        // The wheel takes whole pixels.
        Input::Scroll {
            at: (x, y),
            by: (dx, dy),
        } => json!([{
            "type": "wheel",
            "id": "spul-wheel",
            "actions": [{
                "type": "scroll",
                "x": x.round() as i64,
                "y": y.round() as i64,
                "deltaX": dx.round() as i64,
                "deltaY": dy.round() as i64,
            }],
        }]),
    }
}

/// Presses with the mouse as `how` says, where it is. The keys go down before
/// it and come up after it: of two devices, one does nothing while the other
/// acts.
fn tap(how: &Tap) -> Value {
    let button = match how.button {
        Button::Left => 0,
        Button::Right => 2,
    };
    let press = ["pointerDown", "pointerUp"].map(|which| json!({"type": which, "button": button}));
    let presses = press.iter().cycle().take(2 * how.presses()).cloned();
    if how.holding.is_empty() {
        return pointer(presses.collect());
    }
    let pause = |n: usize| std::iter::repeat(json!({"type": "pause"})).take(n);
    let keys = how.holding.iter().map(|m| modifier(*m));
    let down = keys.clone().map(|k| json!({"type": "keyDown", "value": k}));
    let up = keys.rev().map(|k| json!({"type": "keyUp", "value": k}));
    let mut both = pointer(pause(how.holding.len()).chain(presses).collect());
    let keyboard: Vec<_> = down.chain(pause(2 * how.presses())).chain(up).collect();
    let sources = both.as_array_mut().expect("a list of devices");
    sources.push(json!({"type": "key", "id": "spul-keyboard", "actions": keyboard}));
    both
}

/// A finger that touches `at` and lifts.
fn finger((x, y): (f64, f64)) -> Value {
    json!([{
        "type": "pointer",
        "id": "spul-finger",
        "parameters": {"pointerType": "touch"},
        "actions": [
            {"type": "pointerMove", "x": x, "y": y},
            {"type": "pointerDown", "button": 0},
            {"type": "pointerUp", "button": 0},
        ],
    }])
}

/// One payload for the mouse.
fn pointer(actions: Vec<Value>) -> Value {
    json!([{
        "type": "pointer",
        "id": "spul-mouse",
        "parameters": {"pointerType": "mouse"},
        "actions": actions,
    }])
}

/// The WebDriver Backspace key.
const BACKSPACE: &str = "\u{E003}";

/// The key actions that replace a focused field's text with `text`: select
/// all, then type over the selection, or delete it when `text` is empty.
fn replace_keys(text: &str) -> Vec<Value> {
    let down = |key: &str| json!({"type": "keyDown", "value": key});
    let up = |key: &str| json!({"type": "keyUp", "value": key});
    let mut keys = vec![
        down(SELECT_ALL_MODIFIER),
        down("a"),
        up("a"),
        up(SELECT_ALL_MODIFIER),
    ];
    if text.is_empty() {
        keys.extend([down(BACKSPACE), up(BACKSPACE)]);
    }
    for c in text.chars() {
        let key = webdriver_key(c);
        keys.extend([down(&key), up(&key)]);
    }
    keys
}

/// The WebDriver key for a character: Enter and Tab have their own codes.
fn webdriver_key(c: char) -> String {
    match c {
        '\n' => "\u{E007}".into(),
        '\t' => "\u{E004}".into(),
        c => c.to_string(),
    }
}
