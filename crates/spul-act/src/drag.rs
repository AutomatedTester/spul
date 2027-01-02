//! Dragging: a press, moves with the button down, and a release. The page
//! settles after each, so that it can lift what is dragged and make room.

use serde_json::{json, Value};
use spul_protocol::protocol::{
    ActPerformParams, Bounds, Error, ErrorKind, Locator, Node, ProbeCommand, ProbeWheel,
};

use spul_semantic::Place;

use crate::{
    pipeline::{
        choose, describe, find, landed_elsewhere, not_actionable, probe, probe_in, settle_and_log,
        stands, tell, visible, Aim, Chosen,
    },
    view::{centre, cut},
    ActResult, Actor, Input, Settled,
};

/// How far the first move goes. Pages take a press that moves less for a
/// click, most of them up to 3 to 8 pixels.
const LIFT: f64 = 10.0;

/// How often the mouse goes after what to drop on, as the page scrolls by itself.
const FOLLOWS: usize = 3;

/// Where to let go.
pub(crate) struct Landing {
    /// The element, as it was before the drag.
    pub node: Node,
    /// Where it is, among the frames.
    pub place: Place,
    /// The point in it.
    pub at: (f64, f64),
}

impl Landing {
    /// What the timeline says of it, as of the element that is dragged.
    pub(crate) fn record(&self, locator: &Locator) -> Value {
        json!({
            "locator": locator,
            "node": self.node.id,
            "role": self.node.role,
            "name": self.node.name,
            "point": {"x": self.at.0, "y": self.at.1},
        })
    }
}

pub(crate) fn nowhere() -> Error {
    Error::new(
        ErrorKind::InvalidParams,
        "drag needs the element to drop it on, in to",
    )
}

/// Whether `target` can be dragged to `to`, as far as the tree says.
pub(crate) fn check(target: &Node, to: &Node, session: &str) -> ActResult<()> {
    if to.id == target.id {
        return Err(Error::new(
            ErrorKind::InvalidParams,
            format!("{} cannot be dragged to itself", describe(target)),
        ));
    }
    if !visible(to) {
        return Err(not_actionable(
            format!("{} is not visible, to drop something on", describe(to)),
            session,
        ));
    }
    Ok(())
}

pub(crate) fn too_far(target: &Node, to: &Node, session: &str) -> Error {
    not_actionable(
        format!(
            "{} and {} do not fit in the viewport together, so one cannot be dragged to the \
             other",
            describe(target),
            describe(to)
        ),
        session,
    )
}

/// The box between the middles of two, whose own middle is halfway.
pub(crate) fn between(a: &Bounds, b: &Bounds) -> Bounds {
    let ((ax, ay), (bx, by)) = (centre(a), centre(b));
    Bounds {
        x: ax.min(bx),
        y: ay.min(by),
        width: (ax - bx).abs(),
        height: (ay - by).abs(),
    }
}

/// The part of a turn towards `to` that brings the point halfway from `target`
/// there instead.
pub(crate) fn halfway(turn: ProbeWheel, target: &Bounds, to: &Bounds) -> ProbeWheel {
    let ((x, y), (to_x, to_y)) = (centre(target), centre(to));
    // Not where it does not turn, nor back: a panel near its end turns less.
    let less = |by: f64, half: f64| match by * (by - half) > 0.0 {
        true => by - half,
        false => by,
    };
    ProbeWheel {
        dx: less(turn.dx, (to_x - x) / 2.0),
        dy: less(turn.dy, (to_y - y) / 2.0),
        ..turn
    }
}

/// Drags what was aimed at to where `aim.drop` says; says whether that loaded a
/// new page. The mouse is over it.
pub(crate) async fn drag(
    actor: &Actor<'_>,
    aim: &Aim,
    params: &ActPerformParams,
    chosen: &mut Option<Chosen>,
    cause: &str,
) -> ActResult<bool> {
    let carried = carry(actor, aim, params, chosen, cause).await;
    // The button is not left down, whatever happened.
    let let_go = actor.app.input(Input::LetGo).await;
    if let Err(failed) = carried {
        // The probe waits for the button no more, and the next action starts
        // on a page at rest. The first error is the one to tell.
        if tell(actor, aim, ProbeCommand::DragReleased).await.is_ok() {
            let _ = settle_and_log(actor, 1, Some(cause)).await;
        }
        return Err(failed);
    }
    let released = async {
        tell(actor, aim, ProbeCommand::DragReleased).await?;
        settle_and_log(actor, 1, Some(cause)).await
    }
    .await;
    let settled = match (let_go, released) {
        (Ok(()), settled) => settled?,
        // Firefox fails the release if the page went as it heard of it.
        (Err(_), Ok(settled)) if settled.navigated => settled,
        (Err(failed), _) => return Err(failed.into()),
    };
    // Another page knows nothing of the drag, and came of it.
    if settled.navigated || actor.app.document().await? != aim.document {
        return Ok(true);
    }
    // Nor does one that took its place in the frame.
    if !stands(actor, aim).await? {
        return Ok(false);
    }
    let frame = aim.frame.as_ref().map(|f| f.frame.as_str());
    if probe_in(actor, frame, ProbeCommand::DragEnded).await? != Value::Bool(true) {
        let elsewhere = aim.drop.as_ref().and_then(|d| d.place.frame.as_deref()) != frame;
        if elsewhere {
            return Err(Error::new(
                ErrorKind::ToolError,
                format!(
                    "Spul cannot tell whether {} \"{}\" was dropped: the browser drags it by \
                     itself, and its page heard of no drop. Where to drop it is in another frame, \
                     which may have",
                    aim.role, aim.name
                ),
            ));
        }
        return Err(Error::new(
            ErrorKind::ToolError,
            format!(
                "{} \"{}\" was not dropped: the browser drags it by itself, as something \
                 draggable or selected, and did not drop it as the button was released. For a \
                 tool that drives it, Firefox never does \
                 (https://bugzilla.mozilla.org/show_bug.cgi?id=1515879), and Chrome does not in a \
                 frame of another site",
                aim.role, aim.name
            ),
        ));
    }
    Ok(false)
}

/// Releases the button that a drag left down, as its call was cancelled. The
/// page is left to settle.
pub(crate) async fn let_go(actor: &Actor<'_>) -> ActResult<()> {
    // Firefox fails it if the page is gone.
    let _ = actor.app.input(Input::LetGo).await;
    probe(actor, ProbeCommand::DragReleased).await?;
    Ok(())
}

/// Presses, and moves to where to let go.
async fn carry(
    actor: &Actor<'_>,
    aim: &Aim,
    params: &ActPerformParams,
    chosen: &mut Option<Chosen>,
    cause: &str,
) -> ActResult<()> {
    let session = params.session.as_str();
    let (Some(from), Some(drop), Some(to)) = (aim.point, &aim.drop, &params.to) else {
        return Err(nowhere());
    };
    let leaves = aim.frame.as_ref().is_some_and(|f| !f.holds(&drop.place));
    if leaves && !actor.app.drags_out_to(drop.at) {
        return Err(Error::new(
            ErrorKind::ToolError,
            format!(
                "{} \"{}\" was not dragged: where to drop it is out of a frame that it is in, and \
                 a tool that drives the browser cannot move the mouse there. Firefox takes no \
                 point outside the frame, and Chrome none above or left of it",
                aim.role, aim.name
            ),
        ));
    }
    let not_dragged = |why: &str| {
        not_actionable(
            format!("{} \"{}\" was not dragged: {why}", aim.role, aim.name),
            session,
        )
    };
    let gone = || not_dragged("a new page took its page's place");

    let step = |input| async {
        // Another page knows nothing of what is dragged, and as one comes, what
        // the page is asked can fail.
        match step(actor, aim, input, cause).await {
            Ok(settled) if settled.navigated || landed_elsewhere(&settled, aim) => Err(gone()),
            Ok(_) if aim.frame.is_some() && !stands(actor, aim).await? => Err(gone()),
            Ok(_) => Ok(()),
            Err(failed) => match actor.app.document().await {
                Ok(document) if document != aim.document => Err(gone()),
                _ => Err(failed),
            },
        }
    };

    step(Input::Hold { at: from }).await?;
    let far = ((drop.at.0 - from.0).powi(2) + (drop.at.1 - from.1).powi(2)).sqrt();
    let part = if far > LIFT { LIFT / far } else { 0.5 };
    let lifted = (
        from.0 + (drop.at.0 - from.0) * part,
        from.1 + (drop.at.1 - from.1) * part,
    );
    step(Input::Carry { to: lifted }).await?;

    // The page may have moved things to make room for it.
    let look = actor.tree.look().await?;
    if look.document != aim.document {
        return Err(gone());
    }
    let now = choose(actor, &look.root, &look.document, to, session, chosen)?;
    let at = (
        drop.at.0 + now.bounds.x - drop.node.bounds.x,
        drop.at.1 + now.bounds.y - drop.node.bounds.y,
    );
    if !visible(now) || cut(&look.root, now).is_some() {
        return Err(not_dragged(&format!(
            "{} went out of view as it was lifted",
            describe(now)
        )));
    }
    // The point in what to drop on, wherever that goes.
    let inside = (at.0 - now.bounds.x, at.1 - now.bounds.y);
    let mut place = now.clone();
    let mut stood = both(&look.root, aim, drop);
    let mut at = at;
    'follow: for _ in 0..FOLLOWS {
        // A page looks at where the mouse is as it moves, and may have changed
        // for it: it is told once more.
        let nudged = (at.0, at.1 + if at.1 > from.1 { -1.0 } else { 1.0 });
        for to in [nudged, at] {
            step(Input::Carry { to }).await?;
            // Only then look at the page: on a large one that takes so long that
            // the browser begins to scroll.
            if over(actor, &place, at).await? {
                continue;
            }
            let look = actor.tree.look().await?;
            let stand = both(&look.root, aim, drop);
            let (true, Some((_, b))) = (moved_together(stood, stand), stand) else {
                continue;
            };
            let Some(went) = find(&look.root, &drop.node.id) else {
                continue;
            };
            at = (b.x + inside.0, b.y + inside.1);
            // It may have shrunk, or gone out of its panel's view.
            if !within(at, &look.root.bounds) || !over(actor, went, at).await? {
                break 'follow;
            }
            place = went.clone();
            stood = stand;
            continue 'follow;
        }
        return Ok(());
    }
    Err(Error::new(
        ErrorKind::ToolError,
        format!(
            "{} \"{}\" was not dropped: the page moved as the mouse came to where to drop it, and \
             took that away from the mouse. A browser scrolls a page by itself while a drag is \
             near its edge",
            aim.role, aim.name
        ),
    ))
}

/// Whether the mouse at that point is over the node, or something in it.
async fn over(actor: &Actor<'_>, node: &Node, at: (f64, f64)) -> ActResult<bool> {
    let hit = actor.tree.hit_test(at.0, at.1).await?;
    Ok(hit.is_some_and(|id| find(node, &id).is_some()))
}

/// Whether both went the same way, across or down, as when the browser scrolls a
/// page while a drag is near its edge. A page that makes room for what is dragged
/// moves one of them alone.
fn moved_together(before: Option<(Bounds, Bounds)>, now: Option<(Bounds, Bounds)>) -> bool {
    let (Some((item, place)), Some((item_now, place_now))) = (before, now) else {
        return false;
    };
    let same = |item_by: f64, by: f64| by.abs() >= 1.0 && (by - item_by).abs() < 1.0;
    same(item_now.x - item.x, place_now.x - place.x)
        || same(item_now.y - item.y, place_now.y - place.y)
}

fn within(at: (f64, f64), b: &Bounds) -> bool {
    at.0 >= b.x && at.1 >= b.y && at.0 < b.x + b.width && at.1 < b.y + b.height
}

/// Where what is dragged and what to drop it on are, if both are still there.
fn both(root: &Node, aim: &Aim, drop: &Landing) -> Option<(Bounds, Bounds)> {
    let at = |id| find(root, id).map(|n| n.bounds);
    Some((at(&aim.target)?, at(&drop.node.id)?))
}

/// Sends one input of the drag, tells the probe of it, and settles.
async fn step(actor: &Actor<'_>, aim: &Aim, input: Input, cause: &str) -> ActResult<Settled> {
    let marks = actor.app.marks(&input);
    actor.app.input(input).await?;
    tell(actor, aim, ProbeCommand::DragHeld).await?;
    settle_and_log(actor, marks + 1, Some(cause)).await
}
