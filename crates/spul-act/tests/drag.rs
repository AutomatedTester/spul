//! Dragging, in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`), through the whole action pipeline: what the page
//! moves by itself, and what the browser does (`draggable`).

mod page;

use page::{by, Page};
use spul_browser::BrowserSession;
use spul_protocol::protocol::{ActPerformParams, ErrorKind, Intent, Locator, Node};

/// A board whose page moves the cards, as drag libraries do: it listens on the
/// document once it has drawn the card lifted, and takes a short move for a
/// click. The log says what it hears of the mouse, and whether a script sent it.
const BOARD: &str = "<!doctype html><title>Board</title>
  <style>
    body { user-select: none }
    section { position: absolute; top: 100px; width: 200px; height: 300px }
    #done { left: 400px } .lifted { position: fixed; pointer-events: none }
    #far { position: absolute; top: 3000px } #below { position: absolute; top: calc(100vh + 10px); height: 40px }
  </style>
  <p role=log id=log></p>
  <section aria-label=Todo id=todo><div class=card>Write</div><div class=card>Send</div></section>
  <section aria-label=Done id=done></section>
  <section aria-label=Below id=below></section>
  <section aria-label=Far id=far></section>
  <section aria-label=Hidden style='opacity: 0; left: 800px'></section>
  <script>
    const say = (what, e) => { log.textContent += `${what}${e.isTrusted ? '' : ' by script'}, `; };
    let at, card, listening;
    const move = (e) => {
      if (!card.classList.contains('lifted')) {
        if (Math.hypot(e.x - at[0], e.y - at[1]) < 8) return;
        card.classList.add('lifted');
        say(`lift ${card.textContent}`, e);
      }
      card.style.left = `${e.x}px`;
      card.style.top = `${e.y}px`;
    };
    const up = (e) => {
      removeEventListener('pointermove', move);
      removeEventListener('pointerup', up);
      if (!card.classList.contains('lifted')) return say('click', e);
      card.classList.remove('lifted');
      const onto = document.elementFromPoint(e.x, e.y).closest('section');
      onto?.append(card);
      say(`drop on ${onto?.ariaLabel}`, e);
    };
    addEventListener('pointerdown', (e) => {
      card = e.target.closest('.card');
      at = [e.x, e.y];
      say(`press ${card?.textContent}`, e);
      if (card) requestAnimationFrame(() => setTimeout(() => {
        addEventListener('pointermove', move);
        addEventListener('pointerup', up);
      }));
    });
  </script>";

/// A list that the browser drags from. The item leaves the page as it is
/// dropped, for another in the list it was dropped on.
const LISTS: &str = "<!doctype html><title>Lists</title>
  <p role=log id=log></p>
  <ul aria-label=Shop><li draggable=true id=oak>Oak</li><li draggable=true id=ash>Ash</li></ul>
  <ul aria-label=Basket id=basket style='height:200px;width:300px'></ul>
  <ul aria-label=Shut id=shut><li>Nothing</li></ul>
  <button id=after>After</button>
  <script>
    const say = (what, e) => { log.textContent += `${what}${e.isTrusted ? '' : ' by script'}, `; };
    addEventListener('dragstart', (e) => { e.dataTransfer.setData('text/plain', e.target.id); say(`start ${e.target.id}`, e); });
    basket.ondragover = (e) => e.preventDefault();
    basket.ondrop = async (e) => {
      e.preventDefault();
      const item = document.getElementById(e.dataTransfer.getData('text/plain'));
      say(`drop ${item.id}`, e);
      item.remove();
      await new Promise((done) => setTimeout(done, 5));
      basket.insertAdjacentHTML('beforeend', `<li>${item.textContent} board</li>`);
    };
    addEventListener('dragend', (e) => say(`end ${e.dataTransfer.dropEffect}`, e));
    after.onclick = (e) => say('after', e);
  </script>";

fn drag(from: Locator, to: Locator) -> ActPerformParams {
    ActPerformParams {
        intent: Intent::Drag,
        locator: Some(from),
        to: Some(to),
        ..ActPerformParams::default()
    }
}

fn inside<'t>(root: &'t Node, role: &str, name: &str) -> Vec<&'t str> {
    let found = spul_semantic::matching(root, &by(role, name)).unwrap();
    fn names<'t>(node: &'t Node, all: &mut Vec<&'t str>) {
        if node.children.is_empty() && !node.name.is_empty() {
            all.push(&node.name);
        }
        node.children.iter().for_each(|c| names(c, all));
    }
    let mut all = Vec::new();
    found[0].0.children.iter().for_each(|c| names(c, &mut all));
    all
}

#[tokio::test]
async fn a_page_that_drags_by_itself_hears_a_real_drag() {
    let Some(page) = Page::open(BOARD).await else {
        return;
    };
    page.act(drag(by("text", "Write"), by("region", "Done")))
        .await
        .unwrap();
    assert_eq!(
        page.log().await,
        ["press Write", "lift Write", "drop on Done"]
    );
    let root = page.root().await;
    assert_eq!(inside(&root, "region", "Done"), ["Write"]);

    // Both are brought into view.
    page.act(drag(by("text", "Send"), by("region", "Below")))
        .await
        .unwrap();
    let root = page.root().await;
    assert_eq!(inside(&root, "region", "Below"), ["Send"]);
    page.close().await;
}

/// Two lists that scroll. Each row is 30 pixels, and a list shows less than
/// seven.
#[tokio::test]
async fn what_a_panel_cuts_off_is_dragged_and_dropped_on() {
    let rows = |of: &str| -> String {
        let row = |i| format!("<div class=card>{of} {i}</div>");
        (1..=30).map(row).collect()
    };
    let html = BOARD
        .replace(
            "</style>",
            "section.list { overflow: auto; height: 200px } .card { height: 30px }</style>",
        )
        .replace("closest('section')", "closest('.card, section')")
        .replace(
            "<section aria-label=Below",
            &format!(
                "<section aria-label=One class=list>{}</section>
                 <section aria-label=Two class=list style='left:400px'>{}</section>
                 <section aria-label=Below",
                rows("One"),
                rows("Two")
            ),
        );
    let Some(page) = Page::open(&html).await else {
        return;
    };
    let mut heard = Vec::new();
    // Down and up in one list, only just in reach of each other, and to where
    // the other list has to be scrolled.
    for (from, to) in [
        ("One 2", "One 8"),
        ("One 20", "One 15"),
        ("One 4", "Two 25"),
    ] {
        page.act(drag(by("text", from), by("text", to)))
            .await
            .unwrap();
        heard.extend([format!("press {from}"), format!("lift {from}")]);
        heard.push("drop on null".to_owned());
        let root = page.root().await;
        // The row is in the row it was dropped on.
        let found = spul_semantic::matching(&root, &by("text", from)).unwrap();
        let onto = spul_semantic::matching(&root, &by("text", to)).unwrap();
        let (a, b) = (found[0].0.bounds, onto[0].0.bounds);
        assert!((a.y - b.y).abs() < 31.0 && a.x == b.x, "{a:?} {b:?}");
    }
    assert_eq!(page.log().await, heard);
    page.close().await;
}

#[tokio::test]
async fn a_drag_that_cannot_be_says_why_and_presses_nothing() {
    let Some(page) = Page::open(BOARD).await else {
        return;
    };
    for (to, kind, why) in [
        (
            by("region", "Far"),
            ErrorKind::NotActionable,
            "do not fit in the viewport",
        ),
        (
            by("region", "Hidden"),
            ErrorKind::NotActionable,
            "is not visible",
        ),
        (by("region", "None"), ErrorKind::NotFound, "nothing matches"),
        (by("text", "Write"), ErrorKind::InvalidParams, "to itself"),
    ] {
        let failed = page.act(drag(by("text", "Write"), to)).await.unwrap_err();
        assert_eq!(failed.data.kind, kind, "{failed:?}");
        assert!(failed.message.contains(why), "{}", failed.message);
    }
    assert_eq!(page.log().await, [""; 0]);
    page.close().await;
}

/// Firefox never drops what it drags for a tool that drives it (Mozilla's bug
/// 1515879). That is no fault of the app's, and no pass.
#[tokio::test]
async fn what_the_browser_drags_is_dropped_or_spul_says_that_it_was_not() {
    let Some(page) = Page::open(LISTS).await else {
        return;
    };
    let dragged = page
        .act(drag(by("text", "Oak"), by("list", "Basket")))
        .await;
    if std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox") {
        let failed = dragged.expect_err("Firefox drops now: take this branch out");
        assert_eq!(failed.data.kind, ErrorKind::ToolError);
        assert!(failed.message.contains("1515879"), "{}", failed.message);
    } else {
        dragged.unwrap();
        let root = page.root().await;
        assert_eq!(inside(&root, "list", "Basket"), ["Oak board"]);
        assert_eq!(page.log().await[..2], ["start oak", "drop oak"]);
        // A list that takes nothing: the drag ends all the same.
        page.act(drag(by("text", "Ash"), by("list", "Shut")))
            .await
            .unwrap();
        assert_eq!(page.log().await[2..], ["start ash", "end none"]);
    }
    // What comes next is as after any other action.
    page.act(ActPerformParams {
        locator: Some(by("button", "After")),
        ..ActPerformParams::default()
    })
    .await
    .unwrap();
    assert_eq!(page.log().await.last().unwrap(), "after");
    page.close().await;
}

/// Says what it hears of the mouse, which it keeps while the button is down.
/// What it does as something is dragged is `{moved}`.
const MOUSE: &str = "<!doctype html><title>Mouse</title>
  <style>body { user-select: none }</style>
  <p role=log id=log></p>
  <p>Card</p> <button>Tap</button>
  <section aria-label=Frame><iframe srcdoc='<p>Inside' style='width:300px;height:200px'></iframe></section>
  <script>
    const say = (what) => { log.textContent += `${what}, `; };
    let down = false, moves = 0;
    addEventListener('pointerdown', (e) => {
      e.target.setPointerCapture(e.pointerId); down = true; moves = 0; say('down'); });
    addEventListener('pointerup', () => { down = false; say(`up after ${moves}`); });
    addEventListener('click', (e) => { if (e.target.localName === 'button') say('tap'); });
    addEventListener('pointermove', () => { if (down) { moves += 1; {moved} } });
  </script>";

fn card_to_frame() -> ActPerformParams {
    drag(by("text", "Card"), by("text", "Inside"))
}

#[tokio::test]
async fn a_page_hears_the_drop_over_a_frame() {
    let Some(page) = Page::open(&MOUSE.replace("{moved}", "")).await else {
        return;
    };
    page.act(card_to_frame()).await.unwrap();
    assert_eq!(page.log().await, ["down", "up after 3"]);
    page.close().await;
}

#[tokio::test]
async fn a_page_that_leaves_in_the_middle_of_a_drag_got_no_drop() {
    let html = MOUSE.replace("{moved}", "if (moves === 2) location.href = 'about:blank';");
    let Some(page) = Page::open(&html).await else {
        return;
    };
    let failed = page.act(card_to_frame()).await.unwrap_err();
    assert_eq!(failed.data.kind, ErrorKind::NotActionable, "{failed:?}");
    assert!(failed.message.contains("a new page"), "{}", failed.message);
    page.close().await;
}

/// A client that leaves cancels its call.
#[tokio::test]
async fn a_drag_that_is_cancelled_leaves_no_button_down() {
    let Some(page) = Page::open(&MOUSE.replace("{moved}", "")).await else {
        return;
    };
    let pressed = async {
        while !BrowserSession::button_down(page.browser.as_ref()) {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    };
    tokio::select! {
        done = page.act(card_to_frame()) => panic!("not cancelled: {done:?}"),
        () = pressed => {}
    }
    page.act(ActPerformParams {
        locator: Some(by("button", "Tap")),
        ..ActPerformParams::default()
    })
    .await
    .unwrap();
    assert_eq!(
        page.log().await,
        ["down", "up after 0", "down", "up after 0", "tap"]
    );
    page.close().await;
}

/// A finger is nowhere until it touches, so a tap does not aim. A drag is the
/// mouse's there too, and has to.
#[tokio::test]
async fn a_drag_starts_where_it_is_aimed_on_a_touch_screen() {
    let Some(page) = Page::open(BOARD).await else {
        return;
    };
    page.browser.use_fingers();
    page.act(drag(by("text", "Write"), by("region", "Done")))
        .await
        .unwrap();
    assert_eq!(
        page.log().await,
        ["press Write", "lift Write", "drop on Done"]
    );
    page.close().await;
}

/// A page longer than the window, with something to drop on at its lower edge.
/// It works for as long as a slow machine would once the drag is there.
fn edge(place: &str) -> String {
    format!(
        "<!doctype html><title>Edge</title><style>body {{ margin: 0; height: 200000px }}
           [role=button] {{ height: 30px; width: 200px }}
           #bin {{ {place}; bottom: 0; left: 0 }} #root {{ position: relative; height: 100vh }}</style>
         <p role=log id=log></p>
         <div id=root><div role=button draggable=true id=item>Item</div>
           <div role=button id=bin>Bin</div></div>
         <script>
           item.ondragstart = (e) => e.dataTransfer.setData('text/plain', 'x');
           let busy;
           bin.ondragenter = () => {{ busy ??= setTimeout(() => {{}}, 700); }};
           bin.ondragover = (e) => e.preventDefault();
           bin.ondrop = (e) => {{ e.preventDefault(); log.textContent += `dropped, `; }};
         </script>"
    )
}

/// The browser scrolls a page by itself while a drag is held near its edge, and
/// Chrome never says that this scroll ended.
#[tokio::test]
async fn a_page_that_scrolls_as_a_drag_is_near_its_edge_settles() {
    if std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox") {
        return;
    }
    // The page around a frame scrolls for what is dragged in it, and hears
    // nothing of the mouse.
    let inside = edge("position: absolute")
        .replace("<p role=log id=log></p>", "")
        .replace("log.text", "parent.log.text")
        .replace("200000px", "1500px")
        .replace(
            "<script>",
            "<script>root.style.height = `${parent.innerHeight}px`;",
        );
    let framed = format!(
        "<!doctype html><title>Around</title><style>body {{ margin: 0 }}</style>
         <iframe style='border: 0; width: 400px; height: 1500px; display: block' srcdoc=\"{inside}\">
         </iframe><p role=log id=log></p>"
    );
    for (place, html) in [
        ("fixed", edge("position: fixed")),
        ("absolute", edge("position: absolute")),
        ("in a frame", framed),
    ] {
        let Some(page) = Page::open(&html).await else {
            return;
        };
        let first = page
            .act(drag(by("button", "Item"), by("button", "Bin")))
            .await;
        // The page around the frame is at its end by then, and the bin is gone.
        let dropped = match place {
            "in a frame" => {
                let error = first.unwrap_err();
                assert_eq!(error.data.kind, ErrorKind::ToolError);
                assert!(error.message.contains("the page moved"), "{error:?}");
                vec![]
            }
            _ => vec!["dropped"],
        };
        assert_eq!(page.log().await, dropped, "{place}");
        // It is at rest again, and hears what comes next.
        page.act(drag(by("button", "Item"), by("button", "Bin")))
            .await
            .unwrap();
        assert_eq!(
            page.log().await,
            [dropped, vec!["dropped"]].concat(),
            "{place}"
        );
        page.close().await;
    }
}

/// Pages that move as a drag comes over what to drop it on.
#[tokio::test]
async fn a_page_that_moves_under_a_drag_gets_its_drop() {
    if std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox") {
        return;
    }
    let tall = edge("height: 160px !important; position: absolute");
    let pushes = "let pad = 0; addEventListener('dragover', () => {
           document.body.style.paddingTop = `${pad += 4}px`; }); bin.ondragover =";
    for (why, html) in [
        // By a few pixels at a time, and the mouse stays over it.
        ("a little", tall.replace("bin.ondragover =", pushes)),
        // What is dragged moves first, and by itself.
        (
            "the item first",
            edge("position: absolute").replace(
                "bin.ondragenter = () => {",
                "bin.ondragenter = () => { item.style.marginLeft = '40px';",
            ),
        ),
        // A look at a page this large takes longer than the browser waits before
        // it scrolls.
        (
            "a large page",
            edge("position: absolute")
                .replace("=> {}, 700", "=> {}, 0")
                .replace(
                    "<script>",
                    &format!("{}<script>", "<p>More</p>".repeat(2500)),
                ),
        ),
    ] {
        let Some(page) = Page::open(&html).await else {
            return;
        };
        page.act(drag(by("button", "Item"), by("button", "Bin")))
            .await
            .unwrap();
        assert_eq!(page.log().await, ["dropped"], "{why}");
        page.close().await;
    }
}

/// The bin is smaller once the page has moved, or its panel no longer shows it.
#[tokio::test]
async fn a_drop_that_a_moving_page_took_away_is_told() {
    if std::env::var("SPUL_BROWSER").as_deref() == Ok("firefox") {
        return;
    }
    let shrinks = edge("height: 160px !important; position: absolute").replace(
        "bin.ondragenter = () => {",
        "bin.ondragenter = () => { document.body.style.marginTop = '-170px';
           bin.style.setProperty('height', '40px', 'important'); bin.style.bottom = '120px';",
    );
    let Some(page) = Page::open(&shrinks).await else {
        return;
    };
    let error = page
        .act(drag(by("button", "Item"), by("button", "Bin")))
        .await
        .unwrap_err();
    assert_eq!(error.data.kind, ErrorKind::ToolError);
    assert!(error.message.contains("the page moved"), "{error:?}");
    assert!(page.log().await.is_empty());
    page.close().await;
}
