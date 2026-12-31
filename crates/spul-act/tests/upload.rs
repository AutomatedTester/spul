//! Uploading files, in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`), through the whole action pipeline.

mod page;

use page::{by, Page};
use spul_protocol::protocol::{ActPerformParams, ErrorKind, Intent, Locator};

/// Its log says what the page hears of each file input, whether a script sent
/// it, and what is in the files, once it has read them.
const PAGE: &str = "<!doctype html><title>Photos</title>
  <p role=log id=log></p>
  <label>One photo <input type=file></label>
  <button id=add>Add photos</button>
  <label>Behind a label <input type=file style='position:absolute;width:1px;height:1px;clip-path:inset(50%)'></label>
  <label>Gone <input type=file hidden></label>
  <button id=none>Nothing</button>
  <label>Folder <input type=file webkitdirectory></label>
  <label>Off <input type=file disabled></label>
  <script>
    const say = (what) => { log.textContent += `${what}, `; };
    const watch = (input) => {
      for (const type of ['cancel', 'input', 'change']) input.addEventListener(type, (e) => {
        say(`${type} ${[...input.files].map((f) => f.name).join(' ')}${e.isTrusted ? '' : ' by script'}`);
      });
      input.addEventListener('change', async () => {
        for (const file of input.files) {
          const reader = new FileReader();
          reader.onload = async () => say(`read ${reader.result.length} and ${(await file.text()).length}`);
          reader.readAsText(file);
        }
      });
    };
    document.querySelectorAll('input').forEach(watch);
    // As upload libraries do: an input that is in no document.
    add.onclick = () => {
      const input = document.createElement('input');
      Object.assign(input, { type: 'file', multiple: true });
      watch(input);
      input.click();
    };
  </script>";

fn upload(on: Locator, files: &[&str]) -> ActPerformParams {
    ActPerformParams {
        intent: Intent::Upload,
        files: Some(files.iter().map(|f| (*f).to_owned()).collect()),
        locator: Some(on),
        ..ActPerformParams::default()
    }
}

fn length_of(file: &str) -> usize {
    let at = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(file);
    std::fs::read_to_string(at).unwrap().chars().count()
}

#[tokio::test]
async fn files_are_picked_in_the_dialog_that_a_press_opens() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    let (one, two) = ("Cargo.toml", "tests/upload.rs");
    let mut expected = Vec::new();
    let mut heard = |names: &str, files: &[&str]| {
        expected.push("cancel".to_owned());
        expected.push(format!("input {names}"));
        expected.push(format!("change {names}"));
        let read = files.iter().map(|f| length_of(f));
        expected.extend(read.map(|n| format!("read {n} and {n}")));
    };
    for (on, files, names) in [
        (by("button", "One photo"), &[one][..], "Cargo.toml"),
        (
            by("button", "Add photos"),
            &[one, two],
            "Cargo.toml upload.rs",
        ),
        (by("text", "Behind a label"), &[two], "upload.rs"),
        (by("text", "Gone"), &[one], "Cargo.toml"),
        // Again, as the same button opens another dialog.
        (by("button", "Add photos"), &[two], "upload.rs"),
    ] {
        page.act(upload(on, files)).await.unwrap();
        heard(names, files);
    }
    let mut log = page.log().await;
    // Two files are read at once, and end in any order.
    log[8..10].sort();
    expected[8..10].sort();
    assert_eq!(log, expected);
    page.close().await;
}

#[tokio::test]
async fn an_upload_that_picks_nothing_says_why() {
    let Some(page) = Page::open(PAGE).await else {
        return;
    };
    // A dialog that is left open is not taken for the next one.
    page.act(ActPerformParams {
        locator: Some(by("button", "Add photos")),
        ..ActPerformParams::default()
    })
    .await
    .unwrap();
    let one = &["Cargo.toml"][..];
    for (on, files, kind, why) in [
        (
            by("button", "Nothing"),
            one,
            ErrorKind::NotActionable,
            "opened no dialog",
        ),
        (
            by("button", "One photo"),
            &["Cargo.toml", "src/lib.rs"],
            ErrorKind::NotActionable,
            "one file at a time",
        ),
        (
            by("button", "Behind a label"),
            one,
            ErrorKind::NotActionable,
            "the text of its label",
        ),
        (
            by("button", "Folder"),
            one,
            ErrorKind::ToolError,
            "takes a folder",
        ),
        (
            by("button", "Off"),
            one,
            ErrorKind::NotActionable,
            "is disabled",
        ),
        (
            by("button", "One photo"),
            &["none.png"],
            ErrorKind::InvalidParams,
            "no file none.png",
        ),
    ] {
        let failed = page.act(upload(on, files)).await.unwrap_err();
        assert_eq!(failed.data.kind, kind, "{failed:?}");
        assert!(failed.message.contains(why), "{}", failed.message);
    }
    let log = page.log().await;
    assert!(log.iter().all(|entry| entry == "cancel"), "{log:?}");
    page.close().await;
}
