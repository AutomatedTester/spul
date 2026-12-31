//! An app that is not in a browser goes through the same pipeline as a web
//! page: actions, settling and the virtual clock. The app here is a fake of
//! a phone's checkout screen, driven through [`App`] alone: it takes no
//! WebDriver payload, has no documents and marks a whole text once.

use std::{collections::VecDeque, sync::Mutex, time::Duration};

use async_trait::async_trait;
use serde_json::{json, Value};
use spul_act::{ActResult, Actor, App, Input, VirtualClock};
use spul_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, Bounds, ClockAdvanceParams, ErrorKind, Intent, Locator,
        Node, Outcome, Owner, ProbeMessage,
    },
    timeline::{Origin, RunOutcome, Stream},
    tool::{ToolError, ToolResult},
};
use spul_semantic::{Look, TreeSource};
use spul_timeline::{Hash, TimelineWriter};

const START: f64 = 946_684_800_000.0;
const CEILING: Duration = Duration::from_millis(50);

/// What an input comes to, once the app has done its work.
type Change = Box<dyn FnOnce(&mut Screen) + Send>;

struct Screen {
    version: u64,
    root: Node,
    /// What the probe has yet to say, and what has changed when it does.
    messages: VecDeque<(ProbeMessage, Option<Change>)>,
    inputs: Vec<Input>,
    now_ms: f64,
    /// When the offer runs out, until it has.
    offer_ends_ms: Option<f64>,
    /// Work that never ends once something was pressed.
    stuck: Option<String>,
}

impl Screen {
    fn node(&mut self, id: &str) -> &mut Node {
        let mut nodes = self.root.children.iter_mut();
        nodes.find(|n| n.id == id).expect("a node of the screen")
    }

    fn say(&mut self, text: &str) {
        let said = node("said", "status", text, 60.0, &[]);
        self.root.children.push(said);
        self.version += 1;
    }

    /// Reports an idle from before `mark`, the mark, and the idle at which
    /// `change` is there to see: a wait that ends early misses it.
    fn report(&mut self, mark: &str, change: impl FnOnce(&mut Screen) + Send + 'static) {
        self.messages.push_back((idle(), None));
        self.messages.push_back((busy(mark), None));
        self.messages.push_back(match self.stuck.clone() {
            Some(work) => (busy(&work), None),
            None => (idle(), Some(Box::new(change))),
        });
    }

    fn clock(&self, fired: u64) -> Value {
        json!({
            "now_ms": self.now_ms,
            "fired": fired,
            "pending": self.offer_ends_ms.iter().count(),
            "next_due_ms": self.offer_ends_ms,
        })
    }
}

fn busy(reason: &str) -> ProbeMessage {
    ProbeMessage::Busy {
        reasons: vec![reason.into()],
        soon_due_ms: None,
    }
}

fn idle() -> ProbeMessage {
    ProbeMessage::Idle {
        version: 0,
        soon_due_ms: None,
    }
}

/// A row of the screen, `y` from its top.
fn node(id: &str, role: &str, name: &str, y: f64, actions: &[&str]) -> Node {
    Node {
        id: id.into(),
        role: role.into(),
        name: name.into(),
        value: None,
        states: vec![],
        actions: actions.iter().map(|a| a.to_string()).collect(),
        bounds: Bounds {
            x: 20.0,
            y,
            width: 350.0,
            height: 44.0,
        },
        owner: None,
        children: vec![],
    }
}

fn hit(root: &Node, (x, y): (f64, f64)) -> String {
    let within = |b: &Bounds| x >= b.x && y >= b.y && x < b.x + b.width && y < b.y + b.height;
    let over = root.children.iter().rev().find(|n| within(&n.bounds));
    over.unwrap_or(root).id.clone()
}

struct PhoneApp(Mutex<Screen>);

impl PhoneApp {
    fn new() -> Self {
        let mut root = node("screen", "document", "Checkout", 0.0, &[]);
        root.owner = Some(Owner::App);
        root.bounds = Bounds {
            x: 0.0,
            y: 0.0,
            width: 390.0,
            height: 844.0,
        };
        root.children = vec![
            node("email", "textbox", "Email", 100.0, &["type"]),
            node("pay", "button", "Pay", 200.0, &["press"]),
            node("help", "button", "Help", 1500.0, &["press"]),
        ];
        PhoneApp(Mutex::new(Screen {
            version: 1,
            root,
            messages: VecDeque::new(),
            inputs: vec![],
            now_ms: START,
            offer_ends_ms: Some(START + 30_000.0),
            stuck: None,
        }))
    }

    fn screen(&self) -> std::sync::MutexGuard<'_, Screen> {
        self.0.lock().unwrap()
    }

    fn inputs(&self) -> Vec<Input> {
        self.screen().inputs.clone()
    }

    async fn perform(
        &self,
        intent: Intent,
        role: &str,
        name: &str,
        text: Option<&str>,
    ) -> ActResult<ActPerformResult> {
        let mut actor = Actor::new(self, self, &Discard);
        actor.config.idle_ceiling = CEILING;
        let locator = Locator {
            role: Some(role.into()),
            name: Some(name.into()),
            ..Locator::default()
        };
        actor
            .perform(&ActPerformParams {
                session: "s1".into(),
                intent,
                locator: Some(locator),
                text: text.map(str::to_owned),
                ..ActPerformParams::default()
            })
            .await
    }
}

#[async_trait]
impl App for PhoneApp {
    async fn probe_call(&self, command: Value) -> ToolResult<Value> {
        let mut s = self.screen();
        match command["type"].as_str() {
            Some("mark") => {
                s.report("input", |_| {});
                Ok(Value::Null)
            }
            Some("clock.now") => Ok(s.clock(0)),
            Some("clock.advance") => {
                s.now_ms = command["to_ms"].as_f64().expect("where to move to");
                let fired = s.offer_ends_ms.is_some_and(|due| due <= s.now_ms);
                if fired {
                    s.offer_ends_ms = None;
                }
                s.report("clock", move |s| {
                    if fired {
                        s.say("The offer has ended");
                    }
                });
                Ok(s.clock(fired.into()))
            }
            _ => Err(ToolError::Internal(format!("no handler for {command}"))),
        }
    }

    async fn next_probe_message_from(&self) -> ToolResult<(Option<String>, ProbeMessage)> {
        let next = self.screen().messages.pop_front();
        let Some((mut message, change)) = next else {
            return std::future::pending().await;
        };
        let mut s = self.screen();
        if let Some(change) = change {
            change(&mut s);
        }
        if let ProbeMessage::Idle { version, .. } = &mut message {
            *version = s.version;
        }
        Ok((None, message))
    }

    async fn show(&self) -> ToolResult<bool> {
        Ok(false)
    }

    async fn input(&self, input: Input) -> ToolResult<()> {
        let mut s = self.screen();
        s.inputs.push(input.clone());
        match input {
            // A finger is nowhere until it presses.
            Input::Aim { .. } => {}
            Input::Hover { .. } => return Err(ToolError::NotImplemented("hover on a phone")),
            Input::Press { at } => {
                let pressed = hit(&s.root, at);
                s.report("input", move |s| match pressed.as_str() {
                    "pay" => s.say("Paid"),
                    "help" => s.say("Ask us anything"),
                    _ => {}
                });
            }
            Input::ReplaceText { text } => s.report("input", |s| {
                s.node("email").value = Some(text);
                s.version += 1;
            }),
            Input::Tap { .. } => return Err(ToolError::NotImplemented("such a tap on a phone")),
            Input::Hold { .. } | Input::Carry { .. } | Input::LetGo => {
                return Err(ToolError::NotImplemented("a drag on a phone"))
            }
            Input::Keys { .. } | Input::Chord { .. } => {
                return Err(ToolError::NotImplemented("keys on a phone"))
            }
            Input::Scroll { by: (_, down), .. } => s.report("input", move |s| {
                for n in &mut s.root.children {
                    n.bounds.y -= down;
                }
                s.version += 1;
            }),
        }
        Ok(())
    }

    /// It takes a text whole.
    fn marks(&self, _: &Input) -> usize {
        1
    }
}

#[async_trait]
impl TreeSource for PhoneApp {
    async fn look(&self) -> ToolResult<Look> {
        let s = self.screen();
        Ok(Look {
            document: None,
            version: s.version,
            root: s.root.clone(),
        })
    }
    async fn hit_test(&self, x: f64, y: f64) -> ToolResult<Option<String>> {
        Ok(Some(hit(&self.screen().root, (x, y))))
    }
}

struct Discard;

impl TimelineWriter for Discard {
    fn run(&self) -> &str {
        "r1"
    }
    fn append_from(
        &self,
        _: Stream,
        _: Option<&str>,
        _: Option<&Origin>,
        _: Value,
    ) -> ToolResult<u64> {
        Ok(0)
    }
    fn put_blob(&self, _: &[u8]) -> ToolResult<Hash> {
        Ok(Hash(String::new()))
    }
    fn declare_nondeterminism(&self, _: &str) -> ToolResult<()> {
        Ok(())
    }
    fn finish(&self, _: RunOutcome) -> ToolResult<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_tap_presses_where_it_aimed_and_answers_with_what_changed() {
    let app = PhoneApp::new();
    let done = app.perform(Intent::Tap, "button", "Pay", None).await;
    let done = done.unwrap();

    assert_eq!(done.outcome, Outcome::Pass);
    assert_eq!(done.received_by, "pay");
    let at = (195.0, 222.0);
    assert_eq!(app.inputs(), [Input::Aim { at }, Input::Press { at }]);
    let diff = serde_json::to_string(&done.diff).unwrap();
    assert!(diff.contains("Paid"), "{diff}");
}

#[tokio::test]
async fn typing_hands_over_the_whole_text_and_settles_on_its_one_mark() {
    let app = PhoneApp::new();
    let text = "ada@example.com";
    let typed = app.perform(Intent::Type, "textbox", "Email", Some(text));
    typed.await.unwrap();

    let last = app.inputs().pop();
    assert_eq!(last, Some(Input::ReplaceText { text: text.into() }));
    let value = app.screen().node("email").value.clone();
    assert_eq!(value, Some(text.into()));
}

#[tokio::test]
async fn what_is_off_the_screen_is_scrolled_to_before_the_press() {
    let app = PhoneApp::new();
    let done = app.perform(Intent::Tap, "button", "Help", None).await;

    assert_eq!(done.unwrap().received_by, "help");
    let at = (195.0, 422.0);
    assert_eq!(
        app.inputs(),
        [
            Input::Scroll {
                at,
                by: (0.0, 1100.0)
            },
            Input::Aim { at },
            Input::Press { at },
        ]
    );
}

#[tokio::test]
async fn an_input_the_platform_has_not_is_a_tool_error() {
    let app = PhoneApp::new();
    let hover = app.perform(Intent::Hover, "button", "Pay", None).await;
    assert_eq!(hover.unwrap_err().data.kind, ErrorKind::NotImplemented);
}

#[tokio::test]
async fn an_app_that_stays_busy_is_named_not_waited_for() {
    let app = PhoneApp::new();
    app.screen().stuck = Some("request POST /pay".into());
    let tap = app.perform(Intent::Tap, "button", "Pay", None).await;

    let error = tap.unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::NotIdle);
    assert!(error.message.contains("request POST /pay"), "{error:?}");
}

#[tokio::test]
async fn its_timers_run_on_the_virtual_clock() {
    let app = PhoneApp::new();
    let clock = VirtualClock::new(START, 0);
    let by = ClockAdvanceParams {
        session: "s1".into(),
        ms: Some(30_000.0),
        to: None,
    };
    let moved = clock.advance(&app, &Discard, &by, CEILING).await.unwrap();

    assert_eq!(moved.fired, 1);
    let (_, root) = app.snapshot().await.unwrap();
    let said = root.children.last().map(|n| n.name.as_str());
    assert_eq!(said, Some("The offer has ended"));
}
