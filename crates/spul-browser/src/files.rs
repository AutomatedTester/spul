//! The dialog that a page opens for a person to pick files.
//!
//! The browser shows none: it says that the page asked, and which file input
//! the files are for, which may be hidden or in no document at all. It closes
//! the dialog at once, so the input hears `cancel` before it is given files.

use std::{path::PathBuf, time::Duration};

use serde_json::{json, Value};
use spul_protocol::tool::ToolResult;
use tokio::sync::{
    mpsc::{self, error::TryRecvError},
    Mutex,
};

use crate::{
    bidi::{BidiClient, BidiEvent},
    browser::{internal, user_context_of},
};

/// The event that says a page asked for files.
pub(crate) const FILE_DIALOG_OPENED: &str = "input.fileDialogOpened";

/// A dialog for picking files that a page opened.
#[derive(Debug, Clone, PartialEq)]
pub struct FileDialog {
    /// Whether it takes more than one file.
    pub multiple: bool,
    /// The browsing context of the page, and its file input.
    context: String,
    input: Option<String>,
}

/// The dialogs that the pages of a user context opened.
#[derive(Debug)]
pub(crate) struct FileDialogs(Mutex<mpsc::UnboundedReceiver<BidiEvent>>);

impl FileDialogs {
    pub(crate) fn of(bidi: &BidiClient, user_context: &str) -> Self {
        let user_context = user_context.to_owned();
        FileDialogs(Mutex::new(bidi.events_where(move |e| {
            e.method == FILE_DIALOG_OPENED && user_context_of(&e.params) == user_context
        })))
    }

    /// The next that opened, waiting no longer than `within` for one.
    pub(crate) async fn next(&self, within: Duration) -> ToolResult<Option<FileDialog>> {
        let mut opened = self.0.lock().await;
        let event = match opened.try_recv() {
            Ok(event) => event,
            Err(TryRecvError::Empty) if within.is_zero() => return Ok(None),
            Err(_) => match tokio::time::timeout(within, opened.recv()).await {
                Ok(Some(event)) => event,
                Ok(None) => return Err(internal("the browser went before a file was picked")),
                Err(_) => return Ok(None),
            },
        };
        read(&event.params).map(Some)
    }
}

fn read(params: &Value) -> ToolResult<FileDialog> {
    let Some(context) = params["context"].as_str() else {
        return Err(internal(format!("a file dialog of no page: {params}")));
    };
    // One that the page opens with no file input (showOpenFilePicker) has no
    // element.
    let input = params["element"]["sharedId"].as_str();
    Ok(FileDialog {
        multiple: params["multiple"] == true || input.is_none(),
        context: context.to_owned(),
        input: input.map(str::to_owned),
    })
}

/// Whether a file input takes a folder.
const TAKES_FOLDER: &str = "(input) => input.webkitdirectory === true";

/// Gives the dialog's file input these files, as if a person had picked them.
pub(crate) async fn pick(
    bidi: &BidiClient,
    dialog: &FileDialog,
    files: &[PathBuf],
) -> ToolResult<()> {
    let Some(input) = &dialog.input else {
        return Err(internal(
            "the page opened the dialog with no file input (showOpenFilePicker), and only the \
             files of an input can be picked",
        ));
    };
    let element = json!({"sharedId": input});
    // Chrome says that it gave such an input a file, and does not.
    let asked = json!({
        "functionDeclaration": TAKES_FOLDER,
        "arguments": [element],
        "target": {"context": dialog.context, "sandbox": "spul-files"},
        "awaitPromise": false,
    });
    let folder = bidi.command("script.callFunction", asked).await?;
    if folder["result"]["value"] == true {
        return Err(internal(
            "the file input takes a folder (webkitdirectory), and only files can be picked",
        ));
    }
    let files: Vec<_> = files.iter().map(|f| f.to_string_lossy()).collect();
    let params = json!({
        "context": dialog.context,
        "element": element,
        "files": files,
    });
    bidi.command("input.setFiles", params).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_without_a_file_input_is_one_too() {
        // As showOpenFilePicker opens it. Only picking in it is an error.
        let dialog = read(&json!({"context": "c", "multiple": false})).unwrap();
        assert_eq!(dialog.input, None);
        let dialog = read(&json!({"context": "c", "element": {"sharedId": "e"}})).unwrap();
        assert_eq!(dialog.input.as_deref(), Some("e"));
        assert!(!dialog.multiple);
    }
}
