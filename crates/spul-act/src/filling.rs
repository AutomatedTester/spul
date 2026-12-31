//! Typing into a field that the browser gives parts of its own, such as a date
//! input: the probe says which keys set it, and whether they did.

use serde_json::Value;
use spul_protocol::protocol::{Error, ErrorKind, ProbeCommand, ProbeFilling};

use crate::{
    pipeline::{not_actionable, probe, Aim},
    ActResult, Actor, Input,
};

/// How to type `text` into the field aimed at, which has the focus, and whether
/// it is one with parts.
pub(crate) async fn input(actor: &Actor<'_>, aim: &Aim, text: &str) -> ActResult<(Input, bool)> {
    let as_it_is = Input::ReplaceText { text: text.into() };
    let Some(language) = actor.app.language().await? else {
        return Ok((as_it_is, false));
    };
    let asked = ProbeCommand::Fill {
        node: aim.target.clone(),
        text: text.into(),
        locale: Some(language).filter(|l| !l.is_empty()),
    };
    let filling: Option<ProbeFilling> = serde_json::from_value(probe(actor, asked).await?)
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
            "nothing was typed into {role} \"{name}\": either no keys set it, as with a colour, \
             or it did not get or keep the focus when it was pressed"
        ))),
    }
}

/// An error if the field did not take the text, once its keys are pressed.
pub(crate) async fn check(actor: &Actor<'_>, aim: &Aim, text: &str) -> ActResult<()> {
    if probe(actor, ProbeCommand::Filled).await? == Value::Bool(true) {
        return Ok(());
    }
    Err(tool_error(format!(
        "{} \"{}\" did not take \"{text}\": the browser shows its parts in an order that Spul \
         does not know, or the page kept the keys",
        aim.role, aim.name
    )))
}

/// The page went away with a part of the text only.
pub(crate) fn left_too_soon(aim: &Aim, text: &str, session: &str) -> Error {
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
