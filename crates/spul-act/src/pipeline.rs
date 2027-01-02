//! The input pipeline: resolve, check, scroll into view, aim, move, press
//! on an unchanged tree of the same page, confirm, settle, diff.

use std::time::Duration;

use serde_json::{json, Value};
use spul_browser::{Prompt, Prompted};
use spul_protocol::{
    codes::ErrorCode,
    protocol::{
        ActPerformParams, ActPerformResult, Bounds, Error, ErrorKind, Intent, Locator, Method,
        NextCall, Node, Outcome, ProbeChoice, ProbeCommand, ProbeWheel, TreeDiff, TreeOp,
    },
    timeline::Stream,
};
use spul_semantic::{Look, Place, Resolution};

use crate::{
    closest,
    diff::diff,
    drag::{self, Landing},
    filling, keys,
    tap::Tap,
    tick,
    upload::{self, File},
    view::{
        centre, clip, cut, cut_part, inside, over_frame, pages, seen_around, shown, Around, Cut,
    },
    ActResult, Actor, Input, SettleFrom, Settled,
};

/// Where the pipeline will press, once it has aimed on a still tree.
pub(crate) struct Aim {
    pub(crate) target: String,
    /// The nodes around the target, nearest first, as `{node, role, name}`.
    ancestors: Vec<Value>,
    pub(crate) role: String,
    pub(crate) name: String,
    pub(crate) point: Option<(f64, f64)>,
    /// Whether it is a `<select>` to choose in: the browser draws its list
    /// outside the page, where nothing can be pressed.
    is_select: bool,
    /// Where to drop it, for a drag.
    pub(crate) drop: Option<Landing>,
    /// The document aimed at, if the app can tell.
    pub(crate) document: Option<String>,
    /// The frame it is in, if any.
    pub(crate) frame: Option<InFrame>,
}

/// A frame, and the document it showed.
#[derive(PartialEq)]
pub(crate) struct InFrame {
    pub(crate) frame: String,
    document: Option<String>,
}

impl InFrame {
    fn of(place: &Place) -> Option<InFrame> {
        Some(InFrame {
            frame: place.frame.clone()?,
            document: place.around.last()?.document.clone(),
        })
    }

    /// Whether what is at that place is in this frame, or in one in it.
    pub(crate) fn holds(&self, place: &Place) -> bool {
        place.around.iter().any(|s| s.document == self.document)
    }
}

pub(crate) async fn perform(
    actor: &Actor<'_>,
    params: &ActPerformParams,
) -> ActResult<ActPerformResult> {
    let _answers = Answers(actor.app);
    perform_answering(actor, params).await
}

/// Takes back the answers no dialog asked for once the action is over, also
/// when it failed or was broken off: they are not for the next one's.
struct Answers<'a>(&'a dyn crate::App);

impl Drop for Answers<'_> {
    fn drop(&mut self) {
        let _ = self.0.prompted();
    }
}

async fn perform_answering(
    actor: &Actor<'_>,
    params: &ActPerformParams,
) -> ActResult<ActPerformResult> {
    if params.intent == Intent::Type && params.text.is_none() {
        return Err(Error::new(
            ErrorKind::InvalidParams,
            "type needs the text to type",
        ));
    }
    let how = Tap::of(params)?;
    let session = params.session.as_str();
    let keys = match params.intent {
        Intent::Press => Some(keys::chord(params.key.as_deref())?),
        _ => None,
    };
    let files = match params.intent {
        Intent::Upload => upload::files(actor.repository, params.files.as_deref())?,
        _ => Vec::new(),
    };
    let locator = match (params.intent, &params.locator) {
        (Intent::Press, None) => None,
        _ => Some(params.locator()?),
    };
    let mut first: Option<(Option<String>, u64, Node)> = None;
    let mut chosen: Option<Chosen> = None;
    let mut chosen_to: Option<Chosen> = None;
    // Whether the wheel has turned for what to drop on.
    let mut brought_drop = false;
    // Where what is dragged was then.
    let mut drag_from: Option<Bounds> = None;
    let mut attempts = 0;
    // Where the target was when the wheel last turned, and the points
    // already tried from there.
    let mut scrolled_from: Option<Bounds> = None;
    let mut tried: Vec<(f64, f64)> = Vec::new();
    let mut wheels = 0;
    // A page that is shown again may change, and must not do so between
    // aiming and pressing.
    if actor.app.show().await? {
        mark(actor).await?;
        settle_first(actor, 1).await?;
    }
    if actor.app.button_down() {
        drag::let_go(actor).await?;
        settle_first(actor, 1).await?;
    }
    // A scroll is over once it has aimed.
    if let (Intent::Scroll, Some(answers)) = (params.intent, &params.answers) {
        actor.app.answer_prompts(answers.clone())?;
    }
    let aim = loop {
        if attempts == actor.config.max_attempts {
            let what = locator.map_or_else(|| "the page".into(), describe_locator);
            return Err(not_actionable(
                format!(
                    "{what} did not hold still: the tree changed under it in {attempts} attempts"
                ),
                session,
            ));
        }

        let Look {
            document,
            version,
            root,
        } = actor.tree.look().await?;
        first.get_or_insert_with(|| (document.clone(), version, root.clone()));
        let target = match locator {
            Some(locator) => choose(actor, &root, &document, locator, session, &mut chosen)?,
            None => keys::focused(&root).unwrap_or(&root),
        };
        if params.intent == Intent::Press && (locator.is_none() || keys::focused(target).is_some())
        {
            // The key goes to what has the focus, wherever that is.
            break Aim {
                target: target.id.clone(),
                ancestors: ancestors(&root, &target.id),
                role: target.role.clone(),
                name: target.name.clone(),
                point: None,
                is_select: false,
                drop: None,
                document,
                frame: InFrame::of(&actor.tree.place(&target.id)),
            };
        }
        let (target, option) = match params.intent {
            Intent::Choose => option_of(actor, &root, target, params)?,
            _ => (target, None),
        };
        match tick::to_press(target, params.intent) {
            Ok(true) => {}
            Ok(false) => {
                check_visible(target, params.intent, session)?;
                break Aim {
                    target: target.id.clone(),
                    ancestors: ancestors(&root, &target.id),
                    role: target.role.clone(),
                    name: target.name.clone(),
                    point: None,
                    is_select: false,
                    drop: None,
                    document,
                    frame: InFrame::of(&actor.tree.place(&target.id)),
                };
            }
            Err(why) => return Err(not_actionable(why, session)),
        }
        check_actionable(target, params.intent, session)?;

        let to = match (params.intent, &params.to) {
            (Intent::Drag, Some(to)) => {
                let to = choose(actor, &root, &document, to, session, &mut chosen_to)?;
                drag::check(target, to, session)?;
                Some(to)
            }
            (Intent::Drag, None) => return Err(drag::nowhere()),
            _ => None,
        };

        let mut reach = reach(actor, &root, target, params.intent, session).await?;
        let mut bring = target;
        let mut land = None;
        if reach.away && brought_drop {
            return Err(drag::too_far(target, to.unwrap_or(target), session));
        }
        if let (Some(to), false) = (to, reach.away) {
            // What is dragged is in reach, and has to stay so.
            let mut there = self::reach(actor, &root, to, params.intent, session).await?;
            if there.away {
                brought_drop = true;
                bring = to;
                // A turn that left it where it was is of something that it is
                // not in, and can go all the way.
                let apart = drag_from.replace(target.bounds) == Some(target.bounds);
                if !apart {
                    there.turn = there
                        .turn
                        .map(|turn| drag::halfway(turn, &target.bounds, &to.bounds));
                }
                if find(there.out.page, &target.id).is_some() {
                    there.out.what = drag::between(&target.bounds, &there.out.what);
                }
                reach = there;
            } else {
                land = there.aimed;
            }
        }
        let Reach {
            away: to_scroll,
            in_view,
            turn,
            out,
            aimed,
        } = reach;
        let mut next = None;
        if to_scroll {
            // A turn that moved the target starts afresh; one that did not
            // is tried again from another point, until none is left.
            if scrolled_from != Some(bring.bounds) {
                tried.clear();
            }
            // Over the panel that cuts it off, or the centre of what shows
            // first; other points only once a turn there has moved nothing,
            // as finding them costs hit-tests, or if a frame is there, which
            // would take the turn for itself.
            let middle = rounded(&out.seen);
            let more = !tried.is_empty() || (turn.is_none() && over_frame(out.page, middle));
            let mut turns = match turn {
                Some(turn) => vec![((turn.x, turn.y), (turn.dx, turn.dy))],
                None if more => vec![],
                None => towards(&out.what, vec![middle]),
            };
            if more {
                let mut points = wheel_points(actor, &out, bring).await?;
                if turn.is_some() {
                    // The page is not what cuts it off.
                    points.retain(|at| *at != middle);
                }
                turns.extend(towards(&out.what, points));
            }
            next = turns
                .into_iter()
                .find(|(at, _)| !tried.contains(at))
                .filter(|_| wheels < MAX_WHEELS);
            // A page can keep the wheel. A scroll is done if some of the
            // target shows all the same.
            if next.is_none() {
                let shows = if in_view && params.intent == Intent::Scroll {
                    pick_point(actor, &root, bring, session).await.map(|_| ())
                } else {
                    Err(not_actionable(String::new(), session))
                };
                match shows {
                    Ok(()) => {}
                    Err(e) if e.data.kind != ErrorKind::NotActionable => return Err(e),
                    Err(_) if brought_drop => return Err(drag::too_far(target, bring, session)),
                    Err(_) => {
                        return Err(not_actionable(
                            format!("could not scroll {} into view", describe(bring)),
                            session,
                        ))
                    }
                }
            }
        }
        if let Some((at, by)) = next {
            wheels += 1;
            tried.push(at);
            scrolled_from = Some(bring.bounds);
            turn_wheel(actor, at, by).await?;
            continue; // Scrolling can re-render: look again.
        }
        let place = actor.tree.place(&target.id);
        let frame = InFrame::of(&place);
        // Only aiming counts against a tree that will not hold still.
        attempts += 1;
        if params.intent == Intent::Scroll {
            break Aim {
                target: target.id.clone(),
                ancestors: ancestors(&root, &target.id),
                role: target.role.clone(),
                name: target.name.clone(),
                point: None,
                is_select: false,
                drop: None,
                document,
                frame,
            };
        }

        let point = aimed.expect("only a scroll does not aim");
        let drop = to.zip(land).map(|(to, at)| Landing {
            node: to.clone(),
            place: actor.tree.place(&to.id),
            at,
        });
        if params.intent == Intent::Hover {
            // The move is the hover itself: it waits for the action event,
            // so all it sets off comes after that event and names it.
            break Aim {
                target: target.id.clone(),
                ancestors: ancestors(&root, &target.id),
                role: target.role.clone(),
                name: target.name.clone(),
                point: Some(point),
                is_select: false,
                drop: None,
                document,
                frame,
            };
        }
        // A finger does not aim, and the mouse drags on a touch screen too.
        let get_ready = match params.intent {
            Intent::Drag => Input::Hover { at: point },
            _ => Input::Aim { at: point },
        };
        actor.app.input(get_ready).await?;

        // Press only if nothing changed since aiming. Reading the tree fails
        // if its page goes meanwhile, which is no error if another came.
        let now = actor.tree.look().await;
        let shown = match &now {
            Ok(now) => now.document.clone(),
            Err(_) => actor.app.document().await?,
        };
        let now_at = actor.tree.place(&target.id);
        if shown != document || (now.is_ok() && InFrame::of(&now_at) != frame) {
            // Aim at the new page once it has loaded, as after any action.
            mark(actor).await?;
            settle_first(actor, 1).await?;
            continue;
        }
        // Another frame may well change all the time, as an advert does.
        let still = match place.around[..] {
            [] => now?.version == version,
            _ => now.is_ok() && now_at.around == place.around,
        };
        if still {
            break Aim {
                target: target.id.clone(),
                ancestors: ancestors(&root, &target.id),
                role: target.role.clone(),
                name: target.name.clone(),
                point: Some(point),
                is_select: option.is_some(),
                drop,
                document,
                frame,
            };
        }
    };

    let mut record = json!({
        "intent": params.intent,
        "locator": locator,
        "node": aim.target,
        "role": aim.role,
        "name": aim.name,
        "point": aim.point.map(|(x, y)| json!({"x": x, "y": y})),
        "ancestors": aim.ancestors,
    });
    if let (Intent::Choose, Some(text)) = (params.intent, &params.text) {
        record["text"] = json!(text);
    }
    if let (Intent::Press, Some(key)) = (params.intent, &params.key) {
        record["key"] = json!(key);
    }
    // Only what is asked for: a plain tap's record says none of it.
    if let Some(times) = params.times {
        record["times"] = json!(times);
    }
    if let Some(button) = params.button {
        record["button"] = json!(button);
    }
    if let Some(holding) = &params.holding {
        record["holding"] = json!(holding);
    }
    if let Some(answers) = &params.answers {
        record["answers"] = json!(answers);
        if params.intent != Intent::Scroll {
            // From now on: moving the mouse there was not the action.
            actor.app.answer_prompts(answers.clone())?;
        }
    }
    if let (Some(drop), Some(to)) = (&aim.drop, &params.to) {
        record["to"] = drop.record(to);
    }
    if params.intent == Intent::Upload {
        record["files"] = files.iter().map(|f| f.record.clone()).collect();
    }
    let action = actor.timeline.append(Stream::Action, None, record)?;
    let cause = action.to_string();

    let navigated = match params.intent {
        Intent::Choose if aim.is_select => select(actor, &aim, params, &mut chosen, &cause).await?,
        Intent::Tap if !how.is_plain() => {
            let at = aim.point.expect("a tap has been aimed");
            press_with(actor, &aim, Input::Tap { at, how }, session, &cause).await?
        }
        // It is as asked already.
        Intent::Check | Intent::Uncheck if aim.point.is_none() => false,
        Intent::Tap | Intent::Choose | Intent::Check | Intent::Uncheck => {
            press(actor, &aim, session, &cause).await?
        }
        Intent::Type => {
            press_for_keys(actor, &aim, session, &cause).await?;
            let text = params.text.clone().unwrap_or_default();
            filling::type_into(actor, &aim, text, session, &cause).await?
        }
        Intent::Press => {
            // Pressed only if it has yet to get the focus.
            if aim.point.is_some() {
                press_for_keys(actor, &aim, session, &cause).await?;
                has_focus(actor, &aim, locator, session, &mut chosen).await?;
            }
            let keys = keys.expect("a press has its keys");
            type_keys(actor, &aim, Input::Chord { keys }, session, &cause).await?
        }
        Intent::Drag => drag::drag(actor, &aim, params, &mut chosen_to, &cause).await?,
        Intent::Upload => pick(actor, &aim, &files, session, &cause).await?,
        Intent::Hover => {
            if let Some(at) = aim.point {
                actor.app.input(Input::Hover { at }).await?;
            }
            // The probe marks no pointer move, and a browser sends none
            // when the pointer is already there: ask it to mark this one.
            mark_where(actor, &aim).await?;
            settle_and_log(actor, 1, Some(&cause)).await?.navigated
        }
        // Scroll already settled after each wheel turn.
        Intent::Scroll => false,
    };
    if params.answers.is_some() {
        all_answered(&actor.app.prompted(), session)?;
    }

    let Look {
        document,
        version: to_version,
        root: after,
    } = actor.tree.look().await?;
    let (first_document, from_version, before) =
        first.expect("the loop takes at least one snapshot");
    let unticked = match params.intent {
        Intent::Check | Intent::Uncheck if aim.point.is_some() => {
            let page = (&after, &document);
            not_ticked(actor, page, &aim, params, &mut chosen)?
        }
        _ => None,
    };
    let diff = if navigated || document != first_document {
        // A new page: its probe numbered its nodes afresh, so ids shared
        // with the last page mean nothing. The whole new tree, alone.
        TreeDiff {
            from_version,
            to_version,
            ops: vec![TreeOp::Root { node: after }],
        }
    } else {
        diff(from_version, &before, to_version, &after)
    };
    actor
        .timeline
        .append(Stream::Tree, Some(&cause), json!({ "diff": diff }))?;
    if let Some(why) = unticked {
        return Err(not_actionable(why, session));
    }

    Ok(ActPerformResult {
        outcome: Outcome::Pass,
        received_by: aim.target,
        diff,
        bytes: None,
        handles: None,
        downloads: None,
    })
}

/// Whether each answer was to a dialog that could take it.
fn all_answered(Prompted { asked, left }: &Prompted, session: &str) -> ActResult<()> {
    let named = |p: &Prompt| format!("{} {:?}", p.kind, p.message);
    if let Some(odd) = asked.iter().find(|p| p.takes_no_text()) {
        let why = "takes no text, only true or false, so it was cancelled";
        return Err(not_actionable(format!("the {} {why}", named(odd)), session));
    }
    if *left == 0 {
        return Ok(());
    }
    let opened = match asked.is_empty() {
        true => "the action opened no dialog that asks something".to_owned(),
        false => {
            let asked: Vec<_> = asked.iter().map(named).collect();
            format!("the action opened only {}", asked.join(" and "))
        }
    };
    let left = match left {
        1 => "1 answer was".to_owned(),
        n => format!("{n} answers were"),
    };
    Err(not_actionable(
        format!("{left} not asked for: {opened}"),
        session,
    ))
}

/// Why the box that was pressed is not as asked, on the settled page, or that
/// it is not there to tell. The page may have drawn it again, or have led to
/// another page that has it. The node pressed can by now be another item's, in
/// a list drawn again in place, so it is looked up as at first.
fn not_ticked(
    actor: &Actor<'_>,
    (root, document): (&Node, &Option<String>),
    aim: &Aim,
    params: &ActPerformParams,
    chosen: &mut Option<Chosen>,
) -> ActResult<Option<String>> {
    let locator = params.locator()?;
    // A handle names a node of the page, or of the frame's, it was read from.
    let new_page = *document != aim.document
        || (aim.frame.is_some() && InFrame::of(&actor.tree.place(&aim.target)) != aim.frame);
    let now = if new_page && by_handle(locator) {
        None
    } else {
        let session = params.session.as_str();
        match choose(actor, root, document, locator, session, chosen) {
            Ok(node) => Some(node),
            Err(e) if e.data.kind == ErrorKind::ToolError => return Err(e),
            Err(_) => None,
        }
    };
    Ok(match now {
        Some(node) => tick::still(node, params.intent),
        None => Some(format!(
            "{} \"{}\" was pressed, but it is no longer there, so nothing says whether it is \
             checked; use tap where that is what the app does",
            aim.role, aim.name
        )),
    })
}

fn by_handle(l: &Locator) -> bool {
    l.handle.is_some() || l.within.as_deref().is_some_and(by_handle)
}

/// Asks the probe to mark an input it cannot see for itself.
pub(crate) async fn mark(actor: &Actor<'_>) -> ActResult<()> {
    probe(actor, ProbeCommand::Mark { reason: None }).await?;
    Ok(())
}

/// The same, for what happened in the frame aimed at, if it is in one: the
/// page waits for what the frame does about it.
async fn mark_where(actor: &Actor<'_>, aim: &Aim) -> ActResult<()> {
    tell(actor, aim, ProbeCommand::Mark { reason: None }).await?;
    Ok(())
}

/// Sends a command that marks an input to the probe where the target is, in its
/// frame if it is in one.
pub(crate) async fn tell(actor: &Actor<'_>, aim: &Aim, command: ProbeCommand) -> ActResult<Value> {
    let frame = aim.frame.as_ref().map(|f| f.frame.as_str());
    let reply = probe_in(actor, frame, command).await?;
    // A frame that went on to another page may have marked nothing.
    if frame.is_some() && !stands(actor, aim).await? {
        mark(actor).await?;
    }
    Ok(reply)
}

/// Whether the page aimed at is there, and the frame aimed at in it still
/// shows what it did.
pub(crate) async fn stands(actor: &Actor<'_>, aim: &Aim) -> ActResult<bool> {
    if actor.app.document().await? != aim.document {
        return Ok(false);
    }
    Ok(match &aim.frame {
        None => true,
        Some(InFrame { frame, document }) => actor.app.frame_document(frame).await? == *document,
    })
}

pub(crate) async fn probe(actor: &Actor<'_>, command: ProbeCommand) -> ActResult<Value> {
    probe_in(actor, None, command).await
}

/// Sends a command to the probe of the frame, or of the app itself. One that
/// is gone answers null.
pub(crate) async fn probe_in(
    actor: &Actor<'_>,
    frame: Option<&str>,
    command: ProbeCommand,
) -> ActResult<Value> {
    let command = serde_json::to_value(command).expect("a probe command serialises");
    Ok(match frame {
        None => actor.app.probe_call(command).await?,
        Some(frame) => {
            let reply = actor.app.probe_call_frame(frame, command).await?;
            reply.unwrap_or(Value::Null)
        }
    })
}

/// Presses and settles; says whether that loaded a new page. The browser
/// presses whatever page it shows, so if another took the place of the one
/// aimed at after the last look, the press landed there: an error, not a
/// pass.
async fn press(actor: &Actor<'_>, aim: &Aim, session: &str, cause: &str) -> ActResult<bool> {
    let at = aim.point.expect("a press has been aimed");
    press_with(actor, aim, Input::Press { at }, session, cause).await
}

/// The same with another input that presses.
async fn press_with(
    actor: &Actor<'_>,
    aim: &Aim,
    input: Input,
    session: &str,
    cause: &str,
) -> ActResult<bool> {
    let twice = matches!(&input, Input::Tap { how, .. } if how.twice);
    let mut settled = perform_and_settle(actor, input, cause).await?;
    if twice && settled.navigated {
        // The first click may have led there, and this one is on that page.
        settled.marked_by.pop();
    }
    if landed_elsewhere(&settled, aim) {
        return Err(not_actionable(
            format!(
                "{} \"{}\" was not pressed: a new page took its page's place right \
                 before the press, which landed on the new page",
                aim.role, aim.name
            ),
            session,
        ));
    }
    Ok(settled.navigated)
}

/// How long the dialog for picking files may take to open once the app has
/// settled after the press. The browser says so on its own, and is on time
/// unless there is none.
const DIALOG: Duration = Duration::from_secs(3);

/// Presses what opens the dialog for picking files, picks them there and
/// settles; says whether that loaded a new page.
async fn pick(
    actor: &Actor<'_>,
    aim: &Aim,
    files: &[File],
    session: &str,
    cause: &str,
) -> ActResult<bool> {
    // One that an earlier action opened and left is not this one's.
    while actor.app.file_dialog(Duration::ZERO).await?.is_some() {}
    let navigated = press(actor, aim, session, cause).await?;
    let not_picked = |why: &str| {
        not_actionable(
            format!("no file was picked: {} \"{}\" {why}", aim.role, aim.name),
            session,
        )
    };
    if navigated {
        return Err(not_picked("led to a new page when it was pressed"));
    }
    let Some(dialog) = actor.app.file_dialog(DIALOG).await? else {
        return Err(not_picked(
            "opened no dialog for picking files when it was pressed",
        ));
    };
    if files.len() > 1 && !dialog.multiple {
        return Err(not_picked(&format!(
            "takes one file at a time, and there are {}",
            files.len()
        )));
    }
    let paths: Vec<_> = files.iter().map(|f| f.at.clone()).collect();
    actor.app.pick_files(&dialog, &paths).await?;
    // The page has heard of the files by now, and the probe of nothing.
    mark_where(actor, aim).await?;
    Ok(settle_and_log(actor, 1, Some(cause)).await?.navigated)
}

/// Presses a field so that the keys that come next go to it.
async fn press_for_keys(actor: &Actor<'_>, aim: &Aim, session: &str, cause: &str) -> ActResult<()> {
    press(actor, aim, session, cause).await?;
    // The keys go to whatever page has the focus.
    if !stands(actor, aim).await? {
        return Err(not_actionable(
            format!(
                "nothing was typed into {} \"{}\": a new page took its page's \
                 place after it was pressed",
                aim.role, aim.name
            ),
            session,
        ));
    }
    Ok(())
}

/// Whether what was pressed for a key has the focus now: a page can hand it on.
async fn has_focus(
    actor: &Actor<'_>,
    aim: &Aim,
    locator: Option<&Locator>,
    session: &str,
    chosen: &mut Option<Chosen>,
) -> ActResult<()> {
    let Look { document, root, .. } = actor.tree.look().await?;
    let target = match locator {
        Some(locator) => choose(actor, &root, &document, locator, session, chosen)?,
        None => return Ok(()),
    };
    if keys::focused(target).is_none() {
        return Err(not_actionable(
            format!(
                "the key was not pressed in {} \"{}\": it does not have the focus after it was \
                 pressed",
                aim.role, aim.name
            ),
            session,
        ));
    }
    Ok(())
}

/// Sends keys to what has the focus, and settles; says whether that loaded a
/// new page.
pub(crate) async fn type_keys(
    actor: &Actor<'_>,
    aim: &Aim,
    keys: Input,
    session: &str,
    cause: &str,
) -> ActResult<bool> {
    let what = match keys {
        Input::Chord { .. } => "the key was not pressed in",
        _ => "the text was not all typed into",
    };
    let settled = perform_and_settle(actor, keys, cause).await?;
    if landed_elsewhere(&settled, aim) {
        return Err(not_actionable(
            format!(
                "{what} {} \"{}\": a new page took its \
                 page's place, and keys landed on the new page",
                aim.role, aim.name
            ),
            session,
        ));
    }
    Ok(settled.navigated)
}

/// Chooses an option of the `<select>` aimed at with real input, and settles;
/// says whether that loaded a new page. A press opens the list, and keys that
/// the probe names choose the option. The page can fill the list again as the
/// `<select>` is pressed, or as the field before loses the focus, so the
/// option is looked up after that.
async fn select(
    actor: &Actor<'_>,
    aim: &Aim,
    params: &ActPerformParams,
    chosen: &mut Option<Chosen>,
    cause: &str,
) -> ActResult<bool> {
    let navigated = press(actor, aim, params.session.as_str(), cause).await?;
    let done = match navigated {
        true => Err(not_chosen(aim, params, "pressing it led to a new page")),
        false => choose_with_keys(actor, aim, params, chosen, cause).await,
    };
    if done.is_err() {
        // The list is not left open over the page. Another error came first.
        let frame = aim.frame.as_ref().map(|f| f.frame.as_str());
        let _ = probe_in(actor, frame, ProbeCommand::Chosen).await;
    }
    done
}

fn not_chosen(aim: &Aim, params: &ActPerformParams, why: &str) -> Error {
    not_actionable(
        format!("nothing was chosen in {} \"{}\": {why}", aim.role, aim.name),
        params.session.as_str(),
    )
}

async fn choose_with_keys(
    actor: &Actor<'_>,
    aim: &Aim,
    params: &ActPerformParams,
    chosen: &mut Option<Chosen>,
    cause: &str,
) -> ActResult<bool> {
    let session = params.session.as_str();
    let not_chosen = |why: &str| not_chosen(aim, params, why);
    for _ in 0..actor.config.max_attempts {
        let Look { document, root, .. } = actor.tree.look().await?;
        if document != aim.document || InFrame::of(&actor.tree.place(&aim.target)) != aim.frame {
            return Err(not_chosen("a new page took its page's place"));
        }
        let target = choose(actor, &root, &document, params.locator()?, session, chosen)?;
        let (list, option) = option_of(actor, &root, target, params)?;
        check_actionable(list, params.intent, session)?;
        let Some(node) = option else {
            return Err(not_chosen("the page put another list in its place"));
        };
        let Place { frame, node, .. } = actor.tree.place(&node);
        let frame = frame.as_deref();
        let choice = probe_in(actor, frame, ProbeCommand::Choose { node }).await?;
        let choice: Option<ProbeChoice> = serde_json::from_value(choice).map_err(|e| {
            Error::new(
                ErrorKind::ToolError,
                format!("the probe's answer to choose makes no sense: {e}"),
            )
        })?;
        let Some(ProbeChoice { keys, marks }) = choice else {
            continue; // The page changed since the look.
        };
        if !keys.is_empty() {
            let pressed = actor.app.input(Input::Keys { keys }).await;
            // An answer from another page says nothing of this one.
            let done = probe_in(actor, frame, ProbeCommand::Chosen).await;
            let stayed = stands(actor, aim).await?;
            if stayed {
                pressed?;
                if done? != Value::Bool(true) {
                    return Err(not_chosen(
                        "the browser did not take the option, so look at which one it has now",
                    ));
                }
            }
        }
        // The page hears nothing if the option was chosen already.
        if marks == 0 {
            mark_where(actor, aim).await?;
        }
        let settled = settle_and_log(actor, marks.max(1), Some(cause)).await?;
        if landed_elsewhere(&settled, aim) {
            return Err(not_chosen("a new page took its page's place"));
        }
        return Ok(settled.navigated);
    }
    Err(not_chosen("the page changed the list each time"))
}

/// Whether an input landed on another page than the one aimed at. The page
/// marks what its frames hear, so another page in a frame is not found out.
pub(crate) fn landed_elsewhere(settled: &Settled, aim: &Aim) -> bool {
    let aimed_at = aim.document.as_ref();
    aimed_at.is_some_and(|aimed_at| settled.marked_by.iter().any(|by| by != aimed_at))
}

/// Performs an action's input and settles after its marks.
///
/// Firefox cannot release a button or key on a page that has gone, and says
/// that the whole input failed. If the page saw every press and another page
/// came, the action goes on. That page may have come by itself and not from
/// the press, which no browser tells apart.
pub(crate) async fn perform_and_settle(
    actor: &Actor<'_>,
    input: Input,
    cause: &str,
) -> ActResult<Settled> {
    let inputs = actor.app.marks(&input);
    let from = match &input {
        Input::Tap { how, .. } if how.twice => SettleFrom::DoubleClick { inputs },
        _ => SettleFrom::Input { inputs },
    };
    let performed = actor.app.input(input).await;
    let settled = settle_from(actor, from, Some(cause)).await;
    match performed {
        Ok(()) => settled,
        Err(_) if settled.as_ref().is_ok_and(|s| s.navigated) => settled,
        Err(failed) => Err(failed.into()),
    }
}

/// Settles after `inputs` marks made before the action is recorded, the app
/// and then what runs beside it: an answer the app has may leave work behind,
/// which would end now before the action and now after it.
async fn settle_first(actor: &Actor<'_>, inputs: usize) -> ActResult<()> {
    settle_and_log(actor, inputs, None).await?;
    match actor.beside {
        Some(beside) => beside.settle().await,
        None => Ok(()),
    }
}

/// Settles after `inputs` marks and records the logs.
pub(crate) async fn settle_and_log(
    actor: &Actor<'_>,
    inputs: usize,
    cause: Option<&str>,
) -> ActResult<Settled> {
    settle_from(actor, SettleFrom::Input { inputs }, cause).await
}

async fn settle_from(
    actor: &Actor<'_>,
    from: SettleFrom,
    cause: Option<&str>,
) -> ActResult<Settled> {
    let mut settled = actor.settle_from(from, cause).await?;
    for (level, text) in std::mem::take(&mut settled.logs) {
        actor
            .timeline
            .append(Stream::Log, cause, json!({"level": level, "text": text}))?;
    }
    Ok(settled)
}

/// The node an action chose, on the page it chose it from.
pub(crate) struct Chosen {
    document: Option<String>,
    node: String,
    /// Whether it has been the only match at every look, hidden ones counted.
    alone: bool,
}

/// The node to act on. The first look at a page resolves the locator, and
/// later looks stay with that node: scrolling can reveal another match, or
/// hide this one, and must not swap one for the other. A node drawn again
/// with a new id is followed only if nothing else ever matched.
pub(crate) fn choose<'t>(
    actor: &Actor<'_>,
    root: &'t Node,
    document: &Option<String>,
    locator: &Locator,
    session: &str,
    chosen: &mut Option<Chosen>,
) -> ActResult<&'t Node> {
    let matches = spul_semantic::matching(root, locator)?;
    let alone = matches.len() == 1;
    if let Some(before) = chosen.as_mut().filter(|c| c.document == *document) {
        if let Some((node, _)) = matches.iter().find(|(n, _)| n.id == before.node) {
            before.alone &= alone;
            return Ok(node);
        }
        if !matches.is_empty() && !(alone && before.alone) {
            return Err(not_actionable(
                format!(
                    "the {} this action chose is gone: the page changed before it was \
                     reached, and what matches now may be another",
                    describe_locator(locator)
                ),
                session,
            ));
        }
    }
    let node = resolve_one(actor, root, locator, session)?;
    *chosen = Some(Chosen {
        document: document.clone(),
        node: node.id.clone(),
        alone,
    });
    Ok(node)
}

fn resolve_one<'t>(
    actor: &Actor<'_>,
    root: &'t Node,
    locator: &Locator,
    session: &str,
) -> ActResult<&'t Node> {
    match (actor.resolve)(root, locator)? {
        Resolution::One(id) => find(root, &id).ok_or_else(|| {
            Error::new(
                ErrorKind::ToolError,
                format!("the resolver chose {id}, which is not in the tree"),
            )
        }),
        Resolution::None => Err(Error::new(
            ErrorKind::NotFound,
            format!("nothing matches {}", describe_locator(locator)),
        )
        .with_code(ErrorCode::ElementNotFound)
        .with_next(look_at_tree(session))),
        Resolution::Ambiguous(candidates) => Err(Error::new(
            ErrorKind::Ambiguous,
            format!(
                "{} matches {} nodes; pick one with a candidate's locator",
                describe_locator(locator),
                candidates.len()
            ),
        )
        .with_candidates(candidates)
        .with_next(look_at_tree(session))),
    }
}

/// What choosing acts on: the option itself, where it can be pressed, or the
/// `<select>` with the id of its option.
fn option_of<'t>(
    actor: &Actor<'_>,
    root: &'t Node,
    target: &'t Node,
    params: &ActPerformParams,
) -> ActResult<(&'t Node, Option<String>)> {
    let session = params.session.as_str();
    // A field with this role that is no <select> takes text and no press.
    let is_select = |n: &Node| n.role == "combobox" && has(&n.actions, "press");
    let named = |name: Option<&String>, within: Option<&Locator>| Locator {
        role: Some("option".into()),
        name: name.cloned(),
        within: within.cloned().map(Box::new),
        ..Locator::default()
    };
    if target.role == "option" {
        let name = params.text.as_ref().filter(|name| !name.is_empty());
        if name.is_some() && spul_semantic::matching(target, &named(name, None))?.is_empty() {
            return Err(Error::new(
                ErrorKind::InvalidParams,
                format!(
                    "{} is not the option to choose, {}",
                    describe(target),
                    json!(name)
                ),
            ));
        }
        let mut around = vec![];
        path_to(root, &target.id, &mut around);
        return match around.into_iter().rev().find(|n| is_select(n)) {
            Some(_) if has(&target.states, "disabled") => Err(disabled(target, session)),
            Some(select) => Ok((select, Some(target.id.clone()))),
            None => Ok((target, None)),
        };
    }
    let Some(name) = &params.text else {
        return Err(Error::new(
            ErrorKind::InvalidParams,
            format!("choose needs the option to choose in {}", describe(target)),
        ));
    };
    let is_select = is_select(target);
    let options = |name: Option<&String>| {
        let found = spul_semantic::matching(target, &named(name, None))?;
        let nodes = found.into_iter().map(|(node, _)| node);
        // Those of a <select> are all hidden, as its list is closed.
        let shown = nodes.filter(|n| is_select || !has(&n.states, "hidden"));
        ActResult::Ok(shown.collect::<Vec<_>>())
    };
    if target.role == "combobox" && !is_select && options(None)?.is_empty() {
        return Err(not_actionable(
            format!(
                "{} is no <select>, and the page shows its options elsewhere: tap it or \
                 type into it, then tap the option",
                describe(target)
            ),
            session,
        ));
    }
    let mut found = options(Some(name))?;
    if found.len() > 1 {
        // One that cannot be chosen is not in the way of one that can.
        let enabled = found.iter().filter(|n| !has(&n.states, "disabled"));
        let enabled: Vec<_> = enabled.copied().collect();
        if !enabled.is_empty() {
            found = enabled;
        }
    }
    match found[..] {
        [option] if !is_select => Ok((option, None)),
        [option] if has(&option.states, "disabled") => Err(disabled(option, session)),
        [option] => Ok((target, Some(option.id.clone()))),
        [] => {
            let mut missing = Error::new(
                ErrorKind::NotFound,
                format!("{} has no option \"{name}\"", describe(target)),
            )
            .with_next(look_at_tree(session));
            let there = options(None)?.into_iter();
            let names = there.filter(|n| !has(&n.states, "disabled"));
            let names = names.map(|n| n.name.clone());
            missing.data.choices = Some(closest(name, names.collect()));
            Err(missing)
        }
        // The resolver names each by a locator of its own.
        _ => {
            let all = named(Some(name), params.locator.as_ref());
            let mut several = Error::new(
                ErrorKind::Ambiguous,
                format!(
                    "{} has {} options \"{name}\"; choose one with a candidate's locator",
                    describe(target),
                    found.len()
                ),
            )
            .with_next(look_at_tree(session));
            if let Resolution::Ambiguous(candidates) = (actor.resolve)(root, &all)? {
                several = several.with_candidates(candidates);
            }
            Err(several)
        }
    }
}

fn disabled(n: &Node, session: &str) -> Error {
    not_actionable(format!("{} is disabled", describe(n)), session)
}

fn check_visible(n: &Node, intent: Intent, session: &str) -> ActResult<()> {
    if visible(n) {
        return Ok(());
    }
    // Pages often hide the browser's own box or file input behind a label.
    let hint = match intent {
        Intent::Check | Intent::Uncheck => {
            "; one that the page hides behind its own drawing cannot be pressed yet"
        }
        Intent::Upload => {
            ": upload to what a person presses instead, such as the text of its label"
        }
        _ => "",
    };
    Err(not_actionable(
        format!("{} is not visible{hint}", describe(n)),
        session,
    ))
}

fn check_actionable(n: &Node, intent: Intent, session: &str) -> ActResult<()> {
    check_visible(n, intent, session)?;
    if intent == Intent::Upload && has(&n.states, "disabled") {
        return Err(disabled(n, session));
    }
    if intent == Intent::Press && !has(&n.actions, "type") {
        return Err(unfocused(n, session));
    }
    let needs = match intent {
        Intent::Tap | Intent::Choose | Intent::Check | Intent::Uncheck => Some("press"),
        Intent::Type | Intent::Press => Some("type"),
        Intent::Hover | Intent::Scroll | Intent::Upload | Intent::Drag => None,
    };
    if let Some(action) = needs {
        if has(&n.states, "disabled") {
            return Err(disabled(n, session));
        }
        if !has(&n.actions, action) {
            return Err(not_actionable(
                format!("{} has no \"{action}\" action", describe(n)),
                session,
            ));
        }
    }
    // A press would move a slider, before the key does.
    if intent == Intent::Press && n.role == "slider" {
        return Err(unfocused(n, session));
    }
    Ok(())
}

fn unfocused(n: &Node, session: &str) -> Error {
    not_actionable(
        format!(
            "{} does not have the focus, so the key would go elsewhere: tap it first, or \
             press Tab until it has the focus",
            describe(n)
        ),
        session,
    )
}

/// Visible: not hidden, and its box has an area.
pub(crate) fn visible(n: &Node) -> bool {
    !has(&n.states, "hidden") && n.bounds.width > 0.0 && n.bounds.height > 0.0
}

pub(crate) fn has_state(n: &Node, state: &str) -> bool {
    has(&n.states, state)
}

fn has(list: &[String], what: &str) -> bool {
    list.iter().any(|s| s == what)
}

/// How a node can be reached.
struct Reach<'t> {
    /// Whether something has to be scrolled first.
    away: bool,
    /// Whether the node's middle is in view.
    in_view: bool,
    /// The turn of the wheel that brings it out of a panel that cuts it off.
    turn: Option<ProbeWheel>,
    /// The page or frame to scroll, if it is no panel.
    out: Cut<'t>,
    /// Where to aim at it. A scroll does not aim.
    aimed: Option<(f64, f64)>,
}

/// Finds out how to reach a node. What is out of view is brought there in the
/// page or the frame it is in.
async fn reach<'t>(
    actor: &Actor<'_>,
    root: &'t Node,
    node: &'t Node,
    intent: Intent,
    session: &str,
) -> ActResult<Reach<'t>> {
    let out = cut(root, node);
    let in_view = out.is_none();
    let mut out = out.unwrap_or_else(|| shown(root, node));
    // A panel can cut off what lies in view too. That costs a question, so it
    // is asked only once aiming has failed; a scroll does not aim.
    let mut aimed = None;
    let mut turn = None;
    if in_view && intent != Intent::Scroll {
        match pick_point(actor, root, node, session).await {
            Ok(point) => aimed = Some(point),
            Err(covered) if covered.data.kind != ErrorKind::NotActionable => return Err(covered),
            Err(covered) => {
                turn = panel_turn(actor, root, &out).await?;
                if turn.is_none() {
                    return Err(covered);
                }
            }
        }
    } else {
        turn = panel_turn(actor, root, &out).await?;
    }
    // The panel can be out of view where the wheel is to be turned over it:
    // the page or the frame that cuts it off there is scrolled first.
    let off = turn.and_then(|(turn, node)| cut_part(root, node, at_point(&turn)));
    let mut turn = turn.map(|(turn, _)| turn);
    let away = !in_view || turn.is_some();
    if let Some(off) = off {
        turn = None;
        out = off;
    }
    Ok(Reach {
        away,
        in_view,
        turn,
        out,
        aimed,
    })
}

/// The most wheel turns one action makes to bring its target into view.
const MAX_WHEELS: u32 = 20;

/// The turn at each point that brings the centre of `b` there.
fn towards(b: &Bounds, points: Vec<(f64, f64)>) -> Vec<((f64, f64), (f64, f64))> {
    let (x, y) = centre(b);
    let turn = |at: (f64, f64)| (at, (x - at.0, y - at.1));
    points.into_iter().map(turn).collect()
}

/// The point to turn the wheel at, as a box to bring into view.
fn at_point(turn: &ProbeWheel) -> Bounds {
    Bounds {
        x: turn.x,
        y: turn.y,
        width: 1.0,
        height: 1.0,
    }
}

/// The next turn of the wheel over a panel that hides what is to be brought
/// into view, with the id of a node in the panel's document. Each document
/// knows its own panels only. The outermost comes first, as the wheel cannot
/// be turned over one that is itself hidden.
async fn panel_turn<'t>(
    actor: &Actor<'_>,
    root: &'t Node,
    out: &Cut<'t>,
) -> ActResult<Option<(ProbeWheel, &'t str)>> {
    let (mut node, mut what, mut part) = (out.node, out.what, None);
    let mut found = None;
    for Around { page, frame, .. } in pages(root, node).into_iter().rev() {
        if let Some(turn) = actor.tree.wheel(node, part.as_ref()).await? {
            what = at_point(&turn);
            found = Some((turn, node));
        }
        // What the frame does not show, no panel around it can.
        if !inside(&page.bounds, centre(&what)) {
            what = page.bounds;
        }
        (node, part) = (frame, Some(what));
    }
    Ok(found)
}

/// Turns the wheel at `at`, then settles.
async fn turn_wheel(actor: &Actor<'_>, at: (f64, f64), by: (f64, f64)) -> ActResult<()> {
    let scroll = Input::Scroll { at, by };
    let marks = actor.app.marks(&scroll);
    actor.app.input(scroll).await?;
    settle_first(actor, marks).await
}

/// The centre of a box, rounded: the wheel takes whole pixels.
fn rounded(b: &Bounds) -> (f64, f64) {
    let (x, y) = centre(b);
    (x.round(), y.round())
}

/// Where to turn the wheel to scroll the target into view: the centre of what
/// shows of its page or frame, then the visible centre of each node around
/// the target, nearest first, and of one node in each, where a hit-test lands inside that node. The
/// tree leaves out plain wrappers, so a node here is not always the element
/// that scrolls, but a turn over the target's own table or list reaches the
/// scroller holding it whenever something else sits under the viewport's
/// centre. If a frame does, points beside it come before those over it.
async fn wheel_points(
    actor: &Actor<'_>,
    cut: &Cut<'_>,
    target: &Node,
) -> ActResult<Vec<(f64, f64)>> {
    let mut around = vec![];
    path_to(cut.page, &target.id, &mut around);
    let mut points = vec![rounded(&cut.seen)];
    // around[0] is the page itself, whose box is the viewport.
    for container in around.iter().skip(1).rev() {
        // Then what it holds, up to the first that can be seen: something
        // else can lie over the centre and keep the wheel, as a map does.
        for n in std::iter::once(*container).chain(&container.children) {
            let b = clip(&n.bounds, &cut.seen);
            if b.width < 1.0 || b.height < 1.0 {
                continue;
            }
            let point = rounded(&b);
            if points.contains(&point) {
                continue;
            }
            let Some(id) = actor.tree.hit_test(point.0, point.1).await? else {
                continue;
            };
            if find(n, &id).is_some() {
                points.push(point);
                if n.id != container.id {
                    break;
                }
            }
        }
    }
    if over_frame(cut.page, points[0]) {
        let Bounds {
            x,
            y,
            width,
            height,
        } = cut.seen;
        let beside = BESIDE.map(|(fx, fy)| (x + width * fx, y + height * fy));
        points.extend(beside.map(|(x, y)| (x.round(), y.round())));
        points.sort_by_key(|at| over_frame(cut.page, *at));
    }
    Ok(points)
}

/// Where to turn the wheel past a frame in the middle, as fractions of what
/// shows of the page.
const BESIDE: [(f64, f64); 8] = [
    (0.5, 0.25),
    (0.5, 0.75),
    (0.25, 0.5),
    (0.75, 0.5),
    (0.5, 0.05),
    (0.5, 0.95),
    (0.05, 0.5),
    (0.95, 0.5),
];

/// Pushes the nodes from `n` down to, not including, the one with this id.
pub(crate) fn path_to<'t>(n: &'t Node, id: &str, out: &mut Vec<&'t Node>) -> bool {
    if n.id == id {
        return true;
    }
    out.push(n);
    if n.children.iter().any(|c| path_to(c, id, out)) {
        return true;
    }
    out.pop();
    false
}

/// Where to try, as fractions of the node's visible box: the centre first,
/// then around it.
const AIM_POINTS: [(f64, f64); 9] = [
    (0.5, 0.5),
    (0.25, 0.5),
    (0.75, 0.5),
    (0.5, 0.25),
    (0.5, 0.75),
    (0.25, 0.25),
    (0.75, 0.25),
    (0.25, 0.75),
    (0.75, 0.75),
];

/// The first point in the node's visible box that a hit-test says reaches
/// the node or one of its descendants.
async fn pick_point(
    actor: &Actor<'_>,
    root: &Node,
    target: &Node,
    session: &str,
) -> ActResult<(f64, f64)> {
    let b = clip(&target.bounds, &seen_around(root, &target.id));
    let mut blocker = None;
    for (fx, fy) in AIM_POINTS {
        let point = (b.x + b.width * fx, b.y + b.height * fy);
        match actor.tree.hit_test(point.0, point.1).await? {
            Some(id) if find(target, &id).is_some() => return Ok(point),
            hit => {
                blocker = blocker.or(hit);
            }
        }
    }
    let by = blocker
        .as_deref()
        .and_then(|id| find(root, id))
        .map(describe)
        .unwrap_or_else(|| "something outside the tree".into());
    Err(not_actionable(
        format!(
            "{} is covered by {by} at every point tried",
            describe(target)
        ),
        session,
    ))
}

/// The nodes around the one with this id, nearest first, as action records
/// name them.
fn ancestors(root: &Node, id: &str) -> Vec<Value> {
    fn path<'t>(n: &'t Node, id: &str, out: &mut Vec<&'t Node>) -> bool {
        if n.id == id {
            return true;
        }
        out.push(n);
        if n.children.iter().any(|c| path(c, id, out)) {
            return true;
        }
        out.pop();
        false
    }
    let mut out = vec![];
    path(root, id, &mut out);
    out.iter()
        .rev()
        .map(|n| json!({"node": n.id, "role": n.role, "name": n.name}))
        .collect()
}

/// The node with this id in the subtree, if any.
pub(crate) fn find<'t>(n: &'t Node, id: &str) -> Option<&'t Node> {
    if n.id == id {
        return Some(n);
    }
    n.children.iter().find_map(|c| find(c, id))
}

/// `button "Pay"`, as a person would say it.
pub(crate) fn describe(n: &Node) -> String {
    format!("{} \"{}\"", n.role, n.name)
}

pub(crate) fn describe_locator(l: &Locator) -> String {
    serde_json::to_string(l).unwrap_or_default()
}

pub(crate) fn look_at_tree(session: &str) -> Vec<NextCall> {
    vec![NextCall {
        method: Method::TreeGet,
        params: Some(json!({ "session": session })),
        why: None,
    }]
}

pub(crate) fn not_actionable(message: String, session: &str) -> Error {
    Error::new(ErrorKind::NotActionable, message).with_next(look_at_tree(session))
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use super::*;
    use crate::fake::{self, by_role_name, node, page, FakePage, FakeTimeline};
    use crate::ActConfig;
    use serde_json::{json, Value};
    use spul_protocol::{
        protocol::{ErrorKind, Intent, Locator, Method, Node, Outcome, ProbeMessage, TreeOp},
        timeline::Stream,
    };
    use spul_timeline::TimelineWriter;

    fn actor<'a>(p: &'a FakePage, t: &'a FakeTimeline) -> Actor<'a> {
        Actor {
            app: p,
            tree: p,
            timeline: t,
            resolve: fake::resolve,
            config: ActConfig {
                idle_ceiling: Duration::from_millis(50),
                max_attempts: 3,
            },
            soon: None,
            beside: None,
            repository: None,
        }
    }

    fn act(intent: Intent, locator: Locator) -> ActPerformParams {
        ActPerformParams {
            session: "s1".into(),
            intent,
            locator: Some(locator),
            ..ActPerformParams::default()
        }
    }

    fn tap(role: &str, name: &str) -> ActPerformParams {
        act(Intent::Tap, by_role_name(role, name))
    }

    /// A Pay button at (100, 100), 80 by 30: its centre is (140, 115).
    fn pay() -> Node {
        node("b1", "button", "Pay", (100.0, 100.0, 80.0, 30.0))
    }

    /// Where each pointer move in the inputs went.
    fn moves(p: &FakePage) -> Vec<(f64, f64)> {
        p.inputs()
            .iter()
            .flat_map(|payload| payload.as_array().cloned().unwrap_or_default())
            .flat_map(|s| s["actions"].as_array().cloned().unwrap_or_default())
            .filter(|a| a["type"] == "pointerMove")
            .map(|a| (a["x"].as_f64().unwrap(), a["y"].as_f64().unwrap()))
            .collect()
    }

    fn kinds(p: &FakePage) -> Vec<String> {
        p.primitive_kinds()
    }

    #[tokio::test]
    async fn tap_presses_the_centre_and_replies_with_the_diff() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        p.skip_input(); // the move
        p.on_input(|s| {
            let mut paying = pay();
            paying.name = "Paying".into();
            paying.states = vec!["disabled".into()];
            s.rerender(page(vec![paying]));
        });

        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(r.received_by, "b1");
        assert_eq!(kinds(&p), ["pointerMove", "pointerDown", "pointerUp"]);
        assert_eq!(moves(&p), [(140.0, 115.0)]);
        assert_eq!((r.diff.from_version, r.diff.to_version), (1, 2));
        assert!(matches!(&r.diff.ops[..], [TreeOp::Change { id, .. }] if id == "b1"));
    }

    #[tokio::test]
    async fn a_time_source_a_tap_lets_escape_is_recorded_and_declared() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        p.skip_input(); // the move
        p.on_input(|s| {
            s.messages.push_back(ProbeMessage::ClockEscaped {
                api: "Worker".into(),
                detail: Some("/w.js".into()),
            })
        });
        actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();
        assert!(t.streams().contains(&Stream::Clock));
        assert_eq!(t.declared(), vec!["clock: Worker".to_string()]);
    }

    #[tokio::test]
    async fn a_tap_that_navigates_replies_with_the_new_root() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        let mut receipt = node("p2", "document", "Receipt", (0.0, 0.0, 800.0, 600.0));
        receipt.children = vec![node("h1", "heading", "Paid", (0.0, 0.0, 200.0, 24.0))];
        let next_page = receipt.clone();
        p.skip_input(); // the move
        p.on_input(move |s| s.rerender(next_page));

        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        assert_eq!(r.diff.ops, vec![TreeOp::Root { node: receipt }]);
    }

    #[tokio::test]
    async fn a_tap_that_loads_a_page_with_the_same_root_id_replies_with_the_new_root() {
        // The web probe names every page's root n0 and numbers nodes from
        // scratch, so ids say nothing across a navigation: the load does.
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        let receipt = page(vec![node("b1", "heading", "Paid", (0.0, 0.0, 200.0, 24.0))]);
        let next_page = receipt.clone();
        p.skip_input(); // the move
        p.on_input(move |s| {
            s.rerender(next_page);
            s.navigates = true;
        });

        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        assert_eq!(r.diff.ops, vec![TreeOp::Root { node: receipt }]);
    }

    /// Firefox cannot release a button or key on a page that has gone, and
    /// says that the whole input failed.
    #[tokio::test]
    async fn an_input_cut_short_by_the_page_it_leads_to_is_no_error() {
        let failed = || {
            Some(spul_protocol::tool::ToolError::Internal(
                "NS_ERROR_FAILURE".into(),
            ))
        };
        let receipt = page(vec![node("b1", "heading", "Paid", (0.0, 0.0, 200.0, 24.0))]);
        let t = FakeTimeline::default();
        let p = FakePage::new(page(vec![pay()]));
        let next_page = receipt.clone();
        p.skip_input(); // the move
        p.on_input(move |s| {
            s.rerender(next_page);
            s.navigates = true;
            s.input_error = failed();
        });
        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();
        assert_eq!(r.diff.ops, vec![TreeOp::Root { node: receipt }]);

        // The same failure on a page that stays is the browser's.
        let p = FakePage::new(page(vec![pay()]));
        p.skip_input();
        p.on_input(move |s| s.input_error = failed());
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::ToolError, "{err:?}");
        assert!(err.message.contains("NS_ERROR_FAILURE"), "{err:?}");
    }

    #[tokio::test]
    async fn the_action_record_names_the_nodes_around_the_one_it_reached() {
        let mut dialog = node("d1", "dialog", "Payment", (50.0, 50.0, 400.0, 300.0));
        dialog.children = vec![pay()];
        let p = FakePage::new(page(vec![dialog]));
        let t = FakeTimeline::default();
        actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();
        let body = t.events.lock().unwrap()[0].body.clone();
        assert_eq!(
            body["ancestors"],
            json!([
                {"node": "d1", "role": "dialog", "name": "Payment"},
                {"node": "root", "role": "document", "name": ""}
            ])
        );
    }

    #[tokio::test]
    async fn every_action_is_recorded_with_its_tree_diff() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        let events = t.events.lock().unwrap().clone();
        assert_eq!(t.streams(), [Stream::Action, Stream::Tree]);
        assert_eq!(events[0].body["intent"], "tap");
        assert_eq!(
            events[0].body["locator"],
            json!({"role": "button", "name": "Pay"})
        );
        assert_eq!(events[0].body["node"], "b1");
        assert_eq!(events[1].cause.as_deref(), Some("0"));
        assert!(events[1].body["diff"].is_object());
    }

    #[tokio::test]
    async fn nothing_matching_is_not_found_and_points_at_the_tree() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Cancel"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotFound);
        assert_eq!(err.data.error_code.as_deref(), Some("element-not-found"));
        assert!(err.message.contains("Cancel"), "{}", err.message);
        assert_eq!(err.data.next[0].method, Method::TreeGet);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn two_matches_is_ambiguous_with_candidates() {
        let other = node("b2", "button", "Pay", (300.0, 100.0, 80.0, 30.0));
        let p = FakePage::new(page(vec![pay(), other]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::Ambiguous);
        let ids: Vec<_> = err
            .data
            .candidates
            .iter()
            .map(|c| c.node.as_str())
            .collect();
        assert_eq!(ids, ["b1", "b2"]);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn a_disabled_node_is_not_actionable_and_nothing_is_pressed() {
        let mut b = pay();
        b.states = vec!["disabled".into()];
        let p = FakePage::new(page(vec![b]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains("disabled"), "{}", err.message);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn a_hidden_or_empty_node_is_not_actionable() {
        let mut hidden = pay();
        hidden.states = vec!["hidden".into()];
        let mut empty = pay();
        empty.bounds.width = 0.0;
        for b in [hidden, empty] {
            let p = FakePage::new(page(vec![b]));
            let t = FakeTimeline::default();
            let err = actor(&p, &t)
                .perform(&tap("button", "Pay"))
                .await
                .unwrap_err();
            assert_eq!(err.data.kind, ErrorKind::NotActionable);
            assert!(err.message.contains("not visible"), "{}", err.message);
        }
    }

    #[tokio::test]
    async fn tapping_needs_the_press_action() {
        let p = FakePage::new(page(vec![node(
            "h1",
            "heading",
            "Total",
            (0.0, 0.0, 100.0, 20.0),
        )]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("heading", "Total"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains("press"), "{}", err.message);
    }

    #[tokio::test]
    async fn a_covering_overlay_is_named_and_nothing_is_pressed() {
        let overlay = node("o1", "dialog", "Cookies", (0.0, 0.0, 800.0, 600.0));
        let p = FakePage::new(page(vec![pay(), overlay]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(
            err.message.contains("dialog \"Cookies\""),
            "{}",
            err.message
        );
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn a_partly_covered_node_is_pressed_where_it_shows() {
        // A banner covers the right two thirds of the button, centre included.
        let banner = node("o1", "banner", "Sale", (125.0, 0.0, 675.0, 600.0));
        let p = FakePage::new(page(vec![pay(), banner]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();
        assert_eq!(r.received_by, "b1");
        let (x, y) = moves(&p)[0];
        assert!(
            (100.0..125.0).contains(&x) && (100.0..130.0).contains(&y),
            "{x},{y}"
        );
    }

    #[tokio::test]
    async fn a_hit_on_a_child_of_the_target_counts_as_the_target() {
        let mut b = pay();
        b.children = vec![node("i1", "img", "card", (130.0, 105.0, 20.0, 20.0))];
        let p = FakePage::new(page(vec![b]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();
        assert_eq!(r.received_by, "b1");
        assert_eq!(moves(&p), [(140.0, 115.0)]);
    }

    #[tokio::test]
    async fn an_offscreen_node_is_scrolled_into_view_and_resolved_again() {
        let mut low = pay();
        low.bounds.y = 900.0;
        let p = FakePage::new(page(vec![low]));
        let t = FakeTimeline::default();
        p.on_input(|s| {
            // The scroll lands: the button is now on screen, re-rendered.
            let mut b = pay();
            b.id = "b1-again".into();
            b.bounds.y = 285.0;
            s.rerender(page(vec![b]));
        });

        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        assert_eq!(
            kinds(&p),
            ["scroll", "pointerMove", "pointerDown", "pointerUp"]
        );
        let scroll: Value = p.inputs()[0][0]["actions"][0].clone();
        assert!(scroll["deltaY"].as_f64().unwrap() > 0.0, "{scroll}");
        assert_eq!(r.received_by, "b1-again");
        assert_eq!(moves(&p), [(140.0, 300.0)]);
    }

    /// Two "Pay" buttons: the page's own, far below, and a copy in a header.
    fn pays(own: Option<&str>, own_y: f64, copy_hidden: bool) -> Node {
        let mut copy = node("copy", "button", "Pay", (300.0, 0.0, 80.0, 30.0));
        if copy_hidden {
            copy.states = vec!["hidden".into()];
        }
        let mut all = vec![copy];
        all.extend(own.map(|id| {
            let mut own = pay();
            own.id = id.into();
            own.bounds.y = own_y;
            own
        }));
        page(all)
    }

    /// Taps "Pay" on a page where only the far button is visible at first,
    /// and the scroll to it leads to `after`.
    async fn tap_the_far_pay(after: Node) -> (FakePage, ActResult<ActPerformResult>) {
        let p = FakePage::new(pays(Some("b1"), 900.0, true));
        p.on_input(|s| s.rerender(after));
        let t = FakeTimeline::default();
        let mut actor = actor(&p, &t);
        actor.resolve = spul_semantic::resolve;
        let r = actor.perform(&tap("button", "Pay")).await;
        (p, r)
    }

    fn assert_not_pressed(p: &FakePage, r: ActResult<ActPerformResult>, why: &str) {
        let err = r.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains(why), "{}", err.message);
        assert_eq!(kinds(p), ["scroll"]);
    }

    #[tokio::test]
    async fn a_match_the_scroll_reveals_does_not_take_the_place_of_the_chosen_one() {
        let (p, r) = tap_the_far_pay(pays(Some("b1"), 285.0, false)).await;
        assert_eq!(r.unwrap().received_by, "b1");
        assert_eq!(moves(&p), [(140.0, 300.0)]);
    }

    #[tokio::test]
    async fn a_chosen_node_the_scroll_hides_is_not_swapped_for_the_revealed_one() {
        let mut after = pays(Some("b1"), 285.0, false);
        after.children[1].states = vec!["hidden".into()];
        let (p, r) = tap_the_far_pay(after).await;
        assert_not_pressed(&p, r, "not visible");
    }

    #[tokio::test]
    async fn a_chosen_node_that_goes_is_not_swapped_for_another_match() {
        // Another copy is left, alone or with a new button.
        for own in [None, Some("b2")] {
            let (p, r) = tap_the_far_pay(pays(own, 285.0, false)).await;
            assert_not_pressed(&p, r, "is gone");
        }
    }

    #[tokio::test]
    async fn a_copy_that_came_while_the_chosen_node_was_there_never_replaces_it() {
        // The only match at first. One scroll adds a copy, the next takes
        // the chosen one away.
        let mut far = pay();
        far.bounds.y = 2000.0;
        let p = FakePage::new(page(vec![far]));
        p.on_input(|s| s.rerender(pays(Some("b1"), 900.0, false)));
        p.on_input(|s| s.rerender(pays(None, 0.0, false)));
        let t = FakeTimeline::default();
        let r = actor(&p, &t).perform(&tap("button", "Pay")).await;
        let err = r.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains("is gone"), "{}", err.message);
        assert_eq!(kinds(&p), ["scroll", "scroll"]);
    }

    #[tokio::test]
    async fn a_new_page_is_chosen_from_afresh() {
        // The new page numbers its nodes from scratch, so the id of the node
        // chosen on the last page now names a hidden copy.
        let p = FakePage::new(pays(Some("b1"), 900.0, true));
        p.state.lock().unwrap().document = Some("first".into());
        p.on_input(|s| {
            let mut next = pays(Some("b2"), 285.0, true);
            next.children[0].id = "b1".into();
            s.rerender(next);
            s.document = Some("second".into());
        });
        let t = FakeTimeline::default();
        let mut actor = actor(&p, &t);
        actor.resolve = spul_semantic::resolve;
        let r = actor.perform(&tap("button", "Pay")).await.unwrap();
        assert_eq!(r.received_by, "b2");
    }

    #[tokio::test]
    async fn a_chosen_node_that_becomes_something_else_is_not_pressed() {
        let mut after = pays(Some("b1"), 285.0, false);
        after.children[1].name = "Delete".into();
        let (p, r) = tap_the_far_pay(after).await;
        assert_not_pressed(&p, r, "is gone");
    }

    #[tokio::test]
    async fn a_tree_change_between_aim_and_press_aims_again() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        p.on_snapshot(|_| {}); // the first look
        p.on_snapshot(|s| {
            // After the move, the button has moved.
            let mut b = pay();
            b.bounds.x = 400.0;
            s.rerender(page(vec![b]));
        });

        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();

        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(
            kinds(&p),
            ["pointerMove", "pointerMove", "pointerDown", "pointerUp"]
        );
        assert_eq!(moves(&p), [(140.0, 115.0), (440.0, 115.0)]);
    }

    #[tokio::test]
    async fn a_target_that_never_holds_still_is_not_actionable() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        for _ in 0..20 {
            p.on_snapshot(|s| {
                let root = s.root.clone();
                s.rerender(root);
            });
        }
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains("3 attempts"), "{}", err.message);
        assert!(!kinds(&p).contains(&"pointerDown".to_string()));
    }

    /// The value of every key pressed, in order.
    fn key_downs(p: &FakePage) -> Vec<Value> {
        p.inputs()
            .iter()
            .flat_map(|payload| payload.as_array().cloned().unwrap_or_default())
            .flat_map(|s| s["actions"].as_array().cloned().unwrap_or_default())
            .filter(|a| a["type"] == "keyDown")
            .map(|a| a["value"].clone())
            .collect()
    }

    /// Select all: Control+A, or Command+A on a Mac.
    fn select_all() -> [Value; 2] {
        [json!(crate::select_all::SELECT_ALL_MODIFIER), json!("a")]
    }

    #[tokio::test]
    async fn type_focuses_the_field_selects_what_is_there_then_types_each_character() {
        let field = node("t1", "textbox", "Card number", (100.0, 100.0, 200.0, 30.0));
        let p = FakePage::new(page(vec![field]));
        let t = FakeTimeline::default();
        let mut params = act(Intent::Type, by_role_name("textbox", "Card number"));
        params.text = Some("42".into());

        let r = actor(&p, &t).perform(&params).await.unwrap();

        assert_eq!(r.received_by, "t1");
        assert_eq!(&kinds(&p)[..3], ["pointerMove", "pointerDown", "pointerUp"]);
        let [modifier, a] = select_all();
        assert_eq!(key_downs(&p), [modifier, a, json!("4"), json!("2")]);
    }

    #[tokio::test]
    async fn type_replaces_the_text_already_in_the_field() {
        let mut field = node("t1", "textbox", "Card number", (100.0, 100.0, 200.0, 30.0));
        field.value = Some("1111".into());
        let p = FakePage::new(page(vec![field]));
        let t = FakeTimeline::default();
        let mut params = act(Intent::Type, by_role_name("textbox", "Card number"));
        params.text = Some("42".into());

        actor(&p, &t).perform(&params).await.unwrap();

        // The modifier is held while A is pressed, and released before the
        // text is typed, so the text replaces the selection.
        let keys: Vec<(String, Value)> = p.inputs()[2][0]["actions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| (a["type"].as_str().unwrap().to_owned(), a["value"].clone()))
            .collect();
        let [modifier, a] = select_all();
        let down = |v: &Value| ("keyDown".to_owned(), v.clone());
        let up = |v: &Value| ("keyUp".to_owned(), v.clone());
        assert_eq!(
            keys,
            [
                down(&modifier),
                down(&a),
                up(&a),
                up(&modifier),
                down(&json!("4")),
                up(&json!("4")),
                down(&json!("2")),
                up(&json!("2")),
            ]
        );
    }

    fn typing(text: &str) -> ActPerformParams {
        let mut params = act(Intent::Type, by_role_name("textbox", "Card number"));
        params.text = Some(text.into());
        params
    }

    fn card_field() -> FakePage {
        FakePage::new(page(vec![node(
            "t1",
            "textbox",
            "Card number",
            (100.0, 100.0, 200.0, 30.0),
        )]))
    }

    #[tokio::test]
    async fn typing_waits_for_every_key_and_leaves_nothing_behind() {
        let p = card_field();
        let t = FakeTimeline::default();
        actor(&p, &t).perform(&typing("4242")).await.unwrap();
        assert!(p.state.lock().unwrap().messages.is_empty());
    }

    #[tokio::test]
    async fn the_next_action_does_not_end_on_the_last_actions_leftovers() {
        let field = node("t1", "textbox", "Card number", (100.0, 100.0, 200.0, 30.0));
        let mut b = pay();
        b.bounds.y = 200.0;
        let p = FakePage::new(page(vec![field, b]));
        let t = FakeTimeline::default();
        let a = actor(&p, &t);
        a.perform(&typing("42")).await.unwrap();
        p.skip_input(); // the move
        p.on_input(|s| s.rerender(page(vec![])));
        let r = a.perform(&tap("button", "Pay")).await.unwrap();
        assert_eq!(r.diff.ops.len(), 2);
        assert!(p.state.lock().unwrap().messages.is_empty());
    }

    #[tokio::test]
    async fn typing_empty_text_clears_the_field() {
        let p = card_field();
        let t = FakeTimeline::default();
        let r = actor(&p, &t).perform(&typing("")).await.unwrap();
        assert_eq!(r.outcome, Outcome::Pass);
        let [modifier, a] = select_all();
        assert_eq!(key_downs(&p), [modifier, a, json!("\u{E003}")]);
    }

    #[tokio::test]
    async fn enter_and_tab_are_sent_as_their_webdriver_keys() {
        let p = card_field();
        let t = FakeTimeline::default();
        actor(&p, &t).perform(&typing("a\n\t")).await.unwrap();
        assert_eq!(
            key_downs(&p)[2..],
            [json!("a"), json!("\u{E007}"), json!("\u{E004}")]
        );
    }

    #[tokio::test]
    async fn the_action_record_names_the_node_it_reached() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        let by_handle = Locator {
            handle: Some("b1".into()),
            ..Locator::default()
        };
        actor(&p, &t)
            .perform(&act(Intent::Tap, by_handle))
            .await
            .unwrap();
        let body = t.events.lock().unwrap()[0].body.clone();
        assert_eq!(body["node"], "b1");
        assert_eq!(body["role"], "button");
        assert_eq!(body["name"], "Pay");
    }

    /// A row in an Events table on the left, and a detail pane on the
    /// right under the viewport's centre that takes any wheel turned over
    /// it (a nested scroller), as in the Live view.
    fn events_page(row_y: f64) -> Node {
        let row = node("e12", "button", "Event 12", (20.0, row_y, 200.0, 20.0));
        let mut table = node("t1", "table", "Events", (0.0, 50.0, 300.0, 550.0));
        table.children = vec![row];
        let detail = node("d1", "region", "Detail", (300.0, 0.0, 500.0, 600.0));
        page(vec![table, detail])
    }

    /// Where the last wheel turned.
    fn wheel_at(s: &crate::fake::PageState) -> (f64, f64) {
        let a = &s.inputs.last().unwrap()[0]["actions"][0];
        (a["x"].as_f64().unwrap(), a["y"].as_f64().unwrap())
    }

    /// The page scrolls only when the wheel turns outside the detail pane.
    fn scrolls_unless_over_detail(s: &mut crate::fake::PageState) {
        let (x, _) = wheel_at(s);
        if x < 300.0 {
            s.rerender(events_page(300.0));
        }
    }

    #[tokio::test]
    async fn a_wheel_that_moves_nothing_is_turned_again_over_the_targets_container() {
        let p = FakePage::new(events_page(1200.0));
        let t = FakeTimeline::default();
        p.on_input(scrolls_unless_over_detail); // at the centre: nothing
        p.on_input(scrolls_unless_over_detail); // over the table

        let r = actor(&p, &t)
            .perform(&tap("button", "Event 12"))
            .await
            .unwrap();

        assert_eq!(r.received_by, "e12");
        assert_eq!(
            kinds(&p),
            [
                "scroll",
                "scroll",
                "pointerMove",
                "pointerDown",
                "pointerUp"
            ]
        );
        let at = |i: usize| {
            let a = &p.inputs()[i][0]["actions"][0];
            (a["x"].as_f64().unwrap(), a["y"].as_f64().unwrap())
        };
        assert_eq!(at(0), (400.0, 300.0));
        let (x, y) = at(1);
        assert!(
            (0.0..300.0).contains(&x) && (50.0..600.0).contains(&y),
            "the second turn was at {x},{y}, outside the table"
        );
    }

    #[tokio::test]
    async fn a_target_no_turn_will_move_fails_once_every_point_is_tried() {
        let p = FakePage::new(events_page(1200.0));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Event 12"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains("could not scroll"), "{}", err.message);
        // The centre, then the table: the detail pane is not around it.
        assert_eq!(kinds(&p), ["scroll", "scroll"]);
    }

    #[tokio::test]
    async fn a_target_that_moves_but_never_arrives_stops_at_the_wheel_limit() {
        let p = FakePage::new(events_page(1200.0));
        let t = FakeTimeline::default();
        for i in 0..30 {
            // Each turn moves it, back and forth, never into view.
            let y = if i % 2 == 0 { 1300.0 } else { 1200.0 };
            p.on_input(move |s| s.rerender(events_page(y)));
        }
        let err = actor(&p, &t)
            .perform(&tap("button", "Event 12"))
            .await
            .unwrap_err();
        assert!(err.message.contains("could not scroll"), "{}", err.message);
        assert_eq!(kinds(&p).len(), MAX_WHEELS as usize);
    }

    #[tokio::test]
    async fn a_long_scroll_takes_as_many_wheel_turns_as_it_needs() {
        // Each turn moves the page 200px, and the row starts 1400px down:
        // more turns than the attempts allowed for a tree that will not
        // hold still.
        let p = FakePage::new(events_page(1700.0));
        let t = FakeTimeline::default();
        for y in [1500.0, 1300.0, 1100.0, 900.0, 700.0, 500.0, 300.0] {
            p.on_input(move |s| s.rerender(events_page(y)));
        }

        let r = actor(&p, &t)
            .perform(&tap("button", "Event 12"))
            .await
            .unwrap();

        assert_eq!(r.received_by, "e12");
    }

    #[tokio::test]
    async fn a_node_the_wheel_cannot_bring_into_view_says_so() {
        let mut low = pay();
        low.bounds.y = 900.0;
        let p = FakePage::new(page(vec![low]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotActionable);
        assert!(err.message.contains("could not scroll"), "{}", err.message);
        assert_eq!(kinds(&p), ["scroll"]);
    }

    #[tokio::test]
    async fn type_without_text_is_invalid_params() {
        let field = node("t1", "textbox", "Card number", (100.0, 100.0, 200.0, 30.0));
        let p = FakePage::new(page(vec![field]));
        let t = FakeTimeline::default();
        let err = actor(&p, &t)
            .perform(&act(Intent::Type, by_role_name("textbox", "Card number")))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::InvalidParams);
    }

    #[tokio::test]
    async fn an_app_still_busy_at_the_ceiling_fails_not_idle() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        p.state.lock().unwrap().stuck = Some(vec!["fetch POST /api/pay".into()]);
        let err = actor(&p, &t)
            .perform(&tap("button", "Pay"))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert!(
            err.message.contains("fetch POST /api/pay"),
            "{}",
            err.message
        );
    }

    #[tokio::test]
    async fn hover_only_moves_the_pointer() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t)
            .perform(&act(Intent::Hover, by_role_name("button", "Pay")))
            .await
            .unwrap();
        assert_eq!(r.outcome, Outcome::Pass);
        assert_eq!(kinds(&p), ["pointerMove"]);
    }

    #[tokio::test]
    async fn a_hover_is_recorded_before_the_pointer_moves() {
        let p = FakePage::new(page(vec![pay()]));
        let t = Arc::new(FakeTimeline::default());
        // What the move sets off is recorded as soon as it happens: after
        // the hover that caused it, not on either side of it by luck.
        let timeline = Arc::clone(&t);
        p.on_input(move |_| {
            let request = json!({"phase": "request", "url": "/api/menu"});
            TimelineWriter::append(&*timeline, Stream::Network, None, request).unwrap();
        });
        actor(&p, &t)
            .perform(&act(Intent::Hover, by_role_name("button", "Pay")))
            .await
            .unwrap();
        let streams: Vec<Stream> = t.events.lock().unwrap().iter().map(|e| e.stream).collect();
        assert_eq!(streams, [Stream::Action, Stream::Network, Stream::Tree]);
    }

    #[tokio::test]
    async fn hover_asks_the_probe_to_mark_it_and_settles_on_what_it_opened() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        // Hovering opens a tooltip once a fetch ends: the page reports
        // busy with the fetch, then idle on the new tree.
        p.on_input(|s| {
            let tip = node("t1", "tooltip", "Pay now", (100.0, 140.0, 80.0, 20.0));
            s.rerender(page(vec![pay(), tip]));
        });
        p.state.lock().unwrap().after_mark = Some(vec!["fetch GET /api/tip".into()]);

        let r = actor(&p, &t)
            .perform(&act(Intent::Hover, by_role_name("button", "Pay")))
            .await
            .unwrap();

        assert_eq!(p.probe_calls(), [json!({"type": "mark"})]);
        assert!(p.state.lock().unwrap().messages.is_empty());
        assert!(
            matches!(&r.diff.ops[..], [TreeOp::Add { node, .. }] if node.id == "t1"),
            "{:?}",
            r.diff.ops
        );
    }

    #[tokio::test]
    async fn a_hover_still_busy_at_the_ceiling_fails_not_idle() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        p.state.lock().unwrap().stuck = Some(vec!["timer 300ms".into()]);
        let err = actor(&p, &t)
            .perform(&act(Intent::Hover, by_role_name("button", "Pay")))
            .await
            .unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotIdle);
        assert!(err.message.contains("timer 300ms"), "{}", err.message);
    }

    #[tokio::test]
    async fn scroll_on_a_node_in_view_sends_nothing() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t)
            .perform(&act(Intent::Scroll, by_role_name("button", "Pay")))
            .await
            .unwrap();
        assert_eq!(r.outcome, Outcome::Pass);
        assert!(p.inputs().is_empty());
    }

    #[tokio::test]
    async fn choose_presses_the_option() {
        let p = FakePage::new(page(vec![node(
            "o1",
            "option",
            "Visa",
            (100.0, 100.0, 80.0, 20.0),
        )]));
        let t = FakeTimeline::default();
        let r = actor(&p, &t)
            .perform(&act(Intent::Choose, by_role_name("option", "Visa")))
            .await
            .unwrap();
        assert_eq!(r.received_by, "o1");
        assert_eq!(kinds(&p), ["pointerMove", "pointerDown", "pointerUp"]);
    }

    #[tokio::test]
    async fn probe_messages_left_over_from_before_do_not_end_the_wait_early() {
        let p = FakePage::new(page(vec![pay()]));
        let t = FakeTimeline::default();
        // A timer fired while nobody was acting: busy, then idle at v1.
        p.state.lock().unwrap().messages.extend([
            ProbeMessage::Busy {
                reasons: vec!["timer 10ms".into()],
                soon_due_ms: None,
            },
            ProbeMessage::Idle {
                version: 1,
                soon_due_ms: None,
            },
        ]);
        p.skip_input();
        p.on_input(|s| {
            let root = page(vec![]);
            s.rerender(root);
        });
        let r = actor(&p, &t).perform(&tap("button", "Pay")).await.unwrap();
        assert_eq!(r.diff.ops, vec![TreeOp::Remove { id: "b1".into() }]);
    }
}
