//! Typing into a field that the browser gives parts of its own, such as a date
//! input, or a slider: the probe says which keys set it, and whether they did.

use serde_json::Value;
use spul_protocol::protocol::{Error, ErrorKind, ProbeCommand, ProbeFilling};
use spul_semantic::Place;

use crate::{
    pipeline::{not_actionable, perform_and_settle, probe_in, stands, type_keys, Aim},
    ActResult, Actor, Input,
};

/// Types `text` into the field aimed at, which has been pressed, and settles;
/// says whether that loaded a new page.
pub(crate) async fn type_into(
    actor: &Actor<'_>,
    aim: &Aim,
    text: String,
    session: &str,
    cause: &str,
) -> ActResult<bool> {
    let keys = match input(actor, aim, &text).await? {
        // It has the value already.
        (Input::Keys { keys }, true) if keys.is_empty() => return Ok(false),
        (Input::Keys { keys }, true) => keys,
        (whole, _) => return type_keys(actor, aim, whole, session, cause).await,
    };
    let (begin, last) = match keys.split_last() {
        // On the way to a date or a slider's value there are others, as 3 is to 31. A page that
        // leaves with one of those did not get this one.
        Some((last, begin)) if !text.is_empty() => (begin.to_vec(), vec![last.clone()]),
        _ => (Vec::new(), keys),
    };
    if !begin.is_empty() {
        let begun = perform_and_settle(actor, Input::Keys { keys: begin }, cause).await?;
        if begun.navigated || !stands(actor, aim).await? {
            return Err(left_too_soon(aim, &text, session));
        }
    }
    let navigated = type_keys(actor, aim, Input::Keys { keys: last }, session, cause).await?;
    // Another page says nothing of this one's field.
    if !navigated && stands(actor, aim).await? {
        check(actor, aim, &text).await?;
    }
    Ok(navigated)
}

/// How to type `text` into the field aimed at, which has the focus, and whether
/// it is one with parts.
async fn input(actor: &Actor<'_>, aim: &Aim, text: &str) -> ActResult<(Input, bool)> {
    let as_it_is = Input::ReplaceText { text: text.into() };
    let Some(language) = actor.app.language().await? else {
        return Ok((as_it_is, false));
    };
    let Place { frame, node, .. } = actor.tree.place(&aim.target);
    let asked = ProbeCommand::Fill {
        node,
        text: text.into(),
        locale: Some(language).filter(|l| !l.is_empty()),
    };
    let filling: Option<ProbeFilling> =
        serde_json::from_value(probe_in(actor, frame.as_deref(), asked).await?)
            .map_err(|e| tool_error(format!("the probe's answer to fill makes no sense: {e}")))?;
    let Some(ProbeFilling { keys, takes }) = filling else {
        return Ok((as_it_is, false));
    };
    let (role, name) = (&aim.role, &aim.name);
    match (keys, takes) {
        (Some(keys), _) => Ok((Input::Keys { keys }, true)),
        (None, Some(takes)) => Err(Error::new(
            ErrorKind::InvalidParams,
            format!(
                "\"{text}\" is no value for {role} \"{name}\", which takes one such as {takes}, \
                 however the browser shows it"
            ),
        )),
        (None, None) => Err(tool_error(format!(
            "nothing was typed into {role} \"{name}\": either no keys set it that Spul knows, as with \
             a colour or a slider with too many steps, or it did not get or keep the focus when it \
             was pressed"
        ))),
    }
}

/// An error if the field did not take the text, once its keys are pressed.
async fn check(actor: &Actor<'_>, aim: &Aim, text: &str) -> ActResult<()> {
    let frame = aim.frame.as_ref().map(|f| f.frame.as_str());
    if probe_in(actor, frame, ProbeCommand::Filled).await? == Value::Bool(true) {
        return Ok(());
    }
    Err(tool_error(format!(
        "{} \"{}\" did not take \"{text}\": the browser shows its parts in an order that Spul \
         does not know, or the page kept the keys, drew the field again or set another value",
        aim.role, aim.name
    )))
}

/// The page went away with a part of the text only.
fn left_too_soon(aim: &Aim, text: &str, session: &str) -> Error {
    not_actionable(
        format!(
            "\"{text}\" was not all typed into {} \"{}\": the page left as soon as the field \
             changed, before it had the whole of it",
            aim.role, aim.name
        ),
        session,
    )
}

fn tool_error(message: String) -> Error {
    Error::new(ErrorKind::ToolError, message)
}
