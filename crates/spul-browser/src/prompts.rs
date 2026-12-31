//! The browser's own dialogs that ask a person something: `confirm` and
//! `prompt`.
//!
//! The page stands still while one is open, and so does the input that opened
//! it. So it is answered as it opens, with what the action says that the
//! person answers, or by cancelling it.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard},
};

use serde_json::json;
use spul_protocol::protocol::Answer;
use tokio::task::JoinHandle;

use crate::{
    bidi::{BidiClient, BidiEvent},
    browser::user_context_of,
};

/// The event that says a page opened a dialog.
pub(crate) const PROMPT_OPENED: &str = "browsingContext.userPromptOpened";

/// A dialog that asked something, and what it was answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    /// `confirm` or `prompt`.
    pub kind: String,
    pub message: String,
    /// `None` if there was no answer for it. It was cancelled then.
    pub answer: Option<Answer>,
}

impl Prompt {
    /// Whether it was given a text and takes none. It was cancelled then.
    pub fn takes_no_text(&self) -> bool {
        self.kind != "prompt" && matches!(self.answer, Some(Answer::Text(_)))
    }
}

/// What became of the answers.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Prompted {
    /// The dialogs since the answers were given, in the order they opened.
    pub asked: Vec<Prompt>,
    /// The answers that none asked for.
    pub left: usize,
}

#[derive(Debug, Default)]
struct State {
    answers: VecDeque<Answer>,
    asked: Vec<Prompt>,
}

/// Answers the dialogs of the pages of a user context.
#[derive(Debug)]
pub(crate) struct Prompts {
    state: Arc<Mutex<State>>,
    task: JoinHandle<()>,
}

impl Drop for Prompts {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Prompts {
    pub(crate) fn of(bidi: &BidiClient, user_context: &str) -> Self {
        let user_context = user_context.to_owned();
        // The browser closes those that it says it handles.
        let mut opened = bidi.events_where(move |e| {
            e.method == PROMPT_OPENED
                && e.params["handler"] == "ignore"
                && user_context_of(&e.params) == user_context
        });
        let state = Arc::<Mutex<State>>::default();
        let (answering, sender) = (state.clone(), bidi.sender());
        let task = tokio::spawn(async move {
            while let Some(event) = opened.recv().await {
                let params = lock(&answering).answer(&event);
                sender.send_and_forget("browsingContext.handleUserPrompt", params);
            }
        });
        Prompts { state, task }
    }

    /// Answers the next dialogs with these, and forgets those before.
    pub(crate) fn expect(&self, answers: Vec<Answer>) {
        *lock(&self.state) = State {
            answers: answers.into(),
            asked: Vec::new(),
        };
    }

    /// The dialogs since then. The next one is cancelled, whatever was left.
    pub(crate) fn take(&self) -> Prompted {
        let State { answers, asked } = std::mem::take(&mut *lock(&self.state));
        Prompted {
            asked,
            left: answers.len(),
        }
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

impl State {
    /// Takes the answer for the dialog that `event` tells of, and gives the
    /// parameters that say it to the browser.
    fn answer(&mut self, event: &BidiEvent) -> serde_json::Value {
        let text = |name: &str| event.params[name].as_str().unwrap_or_default().to_owned();
        let prompt = Prompt {
            kind: text("type"),
            message: text("message"),
            answer: self.answers.pop_front(),
        };
        let mut params = json!({"context": event.params["context"], "accept": false});
        match &prompt.answer {
            Some(Answer::Ok(ok)) => params["accept"] = json!(ok),
            Some(Answer::Text(text)) if !prompt.takes_no_text() => {
                params["accept"] = json!(true);
                params["userText"] = json!(text);
            }
            _ => {}
        }
        // OK alone leaves in a prompt what the page put there.
        if prompt.kind == "prompt" && prompt.answer == Some(Answer::Ok(true)) {
            params["userText"] = json!(text("defaultValue"));
        }
        self.asked.push(prompt);
        params
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(kind: &str) -> BidiEvent {
        BidiEvent {
            method: PROMPT_OPENED.into(),
            params: json!({"context": "c", "type": kind, "message": "Name?", "defaultValue": "Oak"}),
        }
    }

    #[test]
    fn each_dialog_takes_the_next_answer_and_is_cancelled_without_one() {
        let text = |t: &str| Answer::Text(t.into());
        let answers = [text("Ash"), Answer::Ok(true), Answer::Ok(true), text("Elm")];
        let mut state = State {
            answers: answers.into(),
            asked: vec![],
        };
        let mut said = |kind| {
            let params = state.answer(&opened(kind));
            (params["accept"] == true, params["userText"].clone())
        };
        assert_eq!(said("prompt"), (true, json!("Ash")));
        assert_eq!(said("prompt"), (true, json!("Oak")));
        assert_eq!(said("confirm"), (true, json!(null)));
        // Nothing can be typed there.
        assert_eq!(said("confirm"), (false, json!(null)));
        assert_eq!(said("confirm"), (false, json!(null)));
        let odd: Vec<_> = state.asked.iter().map(Prompt::takes_no_text).collect();
        assert_eq!(odd, [false, false, false, true, false]);
    }
}
