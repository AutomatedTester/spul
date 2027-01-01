//! The web tree probe in a real browser (Chrome, or Firefox with
//! `SPUL_BROWSER=firefox`), driven only through Spul's own WebDriver BiDi
//! driver (`spul-browser`). One fixture per common pattern.
//!
//! These need the browser; see `web::Page::launch`. Without it a test says
//! so and passes, unless `SPUL_REQUIRE_BROWSER` is set, as it is in CI.

mod web;

use spul_browser::browser::BrowserKind;
use spul_protocol::protocol::{Node, ProbeMessage, TreeDiff, TreeOp};
use spul_semantic::{
    web::{cross_check, Difference, Disagreement},
    TreeSource, TreeStore,
};
use web::*;

struct Fixture {
    name: &'static str,
    html: &'static str,
    tree: &'static str,
}

/// A fixture whose tree really differs in one browser, and why. The
/// fixture's own tree is what every other browser gives.
struct BrowserTree {
    fixture: &'static str,
    browser: BrowserKind,
    tree: &'static str,
    why: &'static str,
}

const BROWSER_TREES: &[BrowserTree] = &[BrowserTree {
    fixture: "a modal dialog hides what is behind it",
    browser: BrowserKind::Firefox,
    tree: r##"
button "Behind" [hidden focusable] {press}
dialog "" [focusable modal]
  button "Pay" [focusable focused] {press}
"##,
    why: "Firefox makes a dialog focusable (its tabIndex is 0); Chrome's is -1",
}];

/// The tree `f` should give in `browser`.
fn expected(f: &Fixture, browser: BrowserKind) -> &'static str {
    BROWSER_TREES
        .iter()
        .find(|t| t.fixture == f.name && t.browser == browser)
        .map_or(f.tree, |t| t.tree)
}

#[test]
fn every_browser_tree_names_a_fixture_and_says_why() {
    for t in BROWSER_TREES {
        let f = FIXTURES.iter().find(|f| f.name == t.fixture);
        assert!(f.is_some(), "no fixture named {:?}", t.fixture);
        assert!(!t.why.is_empty(), "{:?} gives no reason", t.fixture);
        assert_ne!(
            f.unwrap().tree,
            t.tree,
            "{:?} is not a difference",
            t.fixture
        );
    }
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "headings, paragraphs and links",
        html: r##"<h1>Shop</h1><p>Hello <a href="#x">world</a></p>"##,
        tree: r##"
heading "Shop"
paragraph ""
  text "Hello"
  link "world" [focusable] {press}
"##,
    },
    Fixture {
        name: "generic containers are flattened away",
        html: r##"<div><div><span>Hi</span></div><div><button>Go</button></div></div>"##,
        tree: r##"
text "Hi"
button "Go" [focusable] {press}
"##,
    },
    Fixture {
        name: "whitespace in text collapses",
        html: r##"<p>  Lots   of
  space </p>"##,
        tree: r##"
paragraph ""
  text "Lots of space"
"##,
    },
    Fixture {
        name: "text split only by comments is one text, as React's server writes it",
        html: r##"<p>Added <!-- -->2<!-- --> × <!-- -->Mug<!-- -->.</p>"##,
        tree: r##"
paragraph ""
  text "Added 2 × Mug."
"##,
    },
    Fixture {
        name: "an element between two texts keeps them apart",
        html: r##"<p>Added <b>2</b> mugs<br>to your basket</p>"##,
        tree: r##"
paragraph ""
  text "Added"
  text "2"
  text "mugs"
  text "to your basket"
"##,
    },
    Fixture {
        name: "a definition is named by its term, as a field is by its label",
        html: r##"<dl><dt style="text-transform: uppercase">Total <i aria-hidden=true>*</i></dt><dd>£30</dd>
          <dt>Size</dt><dt>Colour</dt><dd>Oak</dd>
          <dt><img alt="Weight" src="data:,"> (kg)</dt><dd aria-label="Heavy">12</dd></dl><dl><dd>Loose</dd></dl>"##,
        tree: r##"
term ""
  text "Total"
definition "Total"
  text "£30"
term ""
  text "Size"
term ""
  text "Colour"
definition "Size Colour"
  text "Oak"
term ""
  img "Weight"
  text "(kg)"
definition "Heavy"
  text "12"
definition ""
  text "Loose"
"##,
    },
    Fixture {
        name: "what only holds the controls for a term is not a definition of it",
        html: r##"<dl>
          <div><dt>Name</dt><dd>Ada</dd><dd><a href="#">Change</a></dd></div>
          <div><dt>Email</dt><dd><a href="#">ada@example.com</a></dd><dd><a href="#">Change</a><b hidden>x</b></dd></div>
          <div><dt hidden>Old</dt><dt>Site</dt><dd title="Her own"><a href="#">example.com</a></dd></div>
          <div><dt>Phone</dt><dd>123</dd><dd>456</dd></div>
        </dl>"##,
        tree: r##"
term ""
  text "Name"
definition "Name"
  text "Ada"
definition ""
  link "Change" [focusable] {press}
term ""
  text "Email"
definition "Email"
  link "ada@example.com" [focusable] {press}
definition ""
  link "Change" [focusable] {press}
term ""
  text "Site"
definition "Site"
  link "example.com" [focusable] {press}
term ""
  text "Phone"
definition "Phone"
  text "123"
definition "Phone"
  text "456"
"##,
    },
    Fixture {
        name: "lines that a page keeps apart stay apart",
        html: "<pre>Paid\n<!-- -->Shipped <!-- -->today</pre>",
        tree: r##"
text "Paid"
text "Shipped today"
"##,
    },
    Fixture {
        name: "a sentence straight under a shadow root is one text",
        html: r##"<div id="host"></div><script>
          host.attachShadow({ mode: "open" }).append("Paid\n", "today");
        </script>"##,
        tree: r##"
text "Paid today"
"##,
    },
    Fixture {
        name: "texts shown in different slots stay apart",
        html: r##"<div id="host">One<!-- -->Two<!-- -->Three</div><script>
          const root = host.attachShadow({ mode: "open", slotAssignment: "manual" });
          root.innerHTML = "<p><slot></slot></p><h2><slot></slot></h2>";
          const [one, two, three] = [...host.childNodes].filter((n) => n.nodeType === 3);
          const [p, h2] = root.querySelectorAll("slot");
          p.assign(one, three);
          h2.assign(two);
        </script>"##,
        tree: r##"
paragraph ""
  text "One"
  text "Three"
heading "Two"
"##,
    },
    Fixture {
        name: "an anchor without href is just text",
        html: r##"<a href="/a">Home</a><a>Not a link</a>"##,
        tree: r##"
link "Home" [focusable] {press}
text "Not a link"
"##,
    },
    Fixture {
        name: "images are named by alt; empty alt is decoration",
        html: r##"<img alt="Logo" width="10" height="10"><img alt="" width="10" height="10">"##,
        tree: r##"
img "Logo"
"##,
    },
    Fixture {
        name: "lists",
        html: r##"<ul><li>Socks</li><li>Shoes <button>Delete</button></li></ul>"##,
        tree: r##"
list ""
  listitem ""
    text "Socks"
  listitem ""
    text "Shoes"
    button "Delete" [focusable] {press}
"##,
    },
    Fixture {
        name: "landmarks",
        html: r##"<header>Top</header><nav aria-label="Main"><a href="#">Home</a></nav>
       <main><h1>Hi</h1><section>Plain</section><section aria-label="Deals">Cheap</section></main>
       <aside>Side</aside><footer>Bottom</footer>"##,
        tree: r##"
banner ""
  text "Top"
navigation "Main"
  link "Home" [focusable] {press}
main ""
  heading "Hi"
  text "Plain"
  region "Deals"
    text "Cheap"
complementary ""
  text "Side"
contentinfo ""
  text "Bottom"
"##,
    },
    Fixture {
        name: "tables",
        html: r##"<table><caption>Prices</caption>
        <tr><th>Item</th><th>Cost</th></tr>
        <tr><td>Socks</td><td>£3</td></tr></table>"##,
        tree: r##"
table "Prices"
  caption ""
    text "Prices"
  rowgroup ""
    row "Item Cost"
      columnheader "Item"
      columnheader "Cost"
    row "Socks £3"
      cell "Socks"
      cell "£3"
"##,
    },
    Fixture {
        name: "label for",
        html: r##"<label for="e">Email</label><input id="e" type="email">"##,
        tree: r##"
text "Email"
textbox "Email" = "" [focusable] {type}
"##,
    },
    Fixture {
        name: "a wrapping label",
        html: r##"<label>Name <input></label>"##,
        tree: r##"
text "Name"
textbox "Name" = "" [focusable] {type}
"##,
    },
    Fixture {
        name: "aria-labelledby",
        html: r##"<span id="l">Search the shop</span><input type="search" aria-labelledby="l">"##,
        tree: r##"
text "Search the shop"
searchbox "Search the shop" = "" [focusable] {type}
"##,
    },
    Fixture {
        name: "aria-label wins over content",
        html: r##"<button aria-label="Close">×</button>"##,
        tree: r##"
button "Close" [focusable] {press}
"##,
    },
    Fixture {
        name: "placeholder and title are last resorts",
        html: r##"<input placeholder="Postcode"><button title="Help"></button>"##,
        tree: r##"
textbox "Postcode" = "" [focusable] {type}
button "Help" [focusable] {press}
"##,
    },
    Fixture {
        name: "names from content include nested elements' names; a button's children are presentational",
        html: r##"<button><img alt="Cart" width="8" height="8"> (3)</button>"##,
        tree: r##"
button "Cart (3)" [focusable] {press}
"##,
    },
    Fixture {
        name: "checkboxes and radios",
        html: r##"<label><input type="checkbox" checked> Gift wrap</label>
       <label><input type="radio" name="s"> Fast</label>
       <label><input type="radio" name="s" checked> Free</label>"##,
        tree: r##"
checkbox "Gift wrap" [focusable checked] {press}
text "Gift wrap"
radio "Fast" [focusable] {press}
text "Fast"
radio "Free" [focusable checked] {press}
text "Free"
"##,
    },
    Fixture {
        name: "one partly ticked is mixed, and the current one of a set is current",
        html: r##"<label><input type="checkbox" id="all" checked> All</label>
       <div role="checkbox" aria-checked="mixed" tabindex="0">Some</div>
       <nav><a href="#a" aria-current="page">Home</a> <a href="#b" aria-current="false">Help</a>
       <a href="#c" aria-current="">Jobs</a></nav>
       <script>document.getElementById("all").indeterminate = true</script>"##,
        tree: r##"
checkbox "All" [focusable mixed] {press}
text "All"
checkbox "Some" [focusable mixed] {press}
navigation ""
  link "Home" [focusable current] {press}
  link "Help" [focusable] {press}
  link "Jobs" [focusable] {press}
"##,
    },
    Fixture {
        name: "a select is a combobox whose value is the chosen option",
        html: r##"<label for="c">Country</label>
       <select id="c"><option>France</option><option selected>Spain</option></select>"##,
        tree: r##"
text "Country"
combobox "Country" = "Spain" [focusable] {press}
  option "France" [hidden] {press}
  option "Spain" [hidden selected] {press}
"##,
    },
    Fixture {
        name: "a multi-select is a listbox of options",
        html: r##"<select multiple aria-label="Sizes"><option selected>S</option><option>M</option></select>"##,
        tree: r##"
listbox "Sizes" [focusable]
  option "S" [selected] {press}
  option "M" {press}
"##,
    },
    Fixture {
        name: "textarea, readonly and required",
        html: r##"<label>Notes <textarea required readonly>hi</textarea></label>"##,
        tree: r##"
text "Notes"
textbox "Notes" = "hi" [focusable readonly required] {type}
"##,
    },
    Fixture {
        name: "a disabled fieldset disables what it holds",
        html: r##"<fieldset disabled><legend>Card</legend><input aria-label="Number"><button>Pay</button></fieldset>"##,
        tree: r##"
group "Card" [disabled]
  text "Card"
  textbox "Number" = "" [disabled] {type}
  button "Pay" [disabled] {press}
"##,
    },
    Fixture {
        name: "aria-invalid",
        html: r##"<input aria-label="Email" aria-invalid="true">"##,
        tree: r##"
textbox "Email" = "" [focusable invalid] {type}
"##,
    },
    Fixture {
        name: "input buttons",
        html: r##"<form aria-label="Login"><input type="submit"><input type="reset"><input type="button" value="Help"></form>"##,
        tree: r##"
form "Login"
  button "Submit" [focusable] {press}
  button "Reset" [focusable] {press}
  button "Help" [focusable] {press}
"##,
    },
    Fixture {
        name: "number inputs, sliders and progress",
        html: r##"<input type="number" aria-label="Qty" value="2">
       <input type="range" aria-label="Volume" min="0" max="10" value="7">
       <progress aria-label="Upload" value="30" max="100"></progress>"##,
        tree: r##"
spinbutton "Qty" = "2" [focusable] {type}
slider "Volume" = "7" [focusable]
progressbar "Upload" = "30"
"##,
    },
    Fixture {
        name: "contenteditable is a textbox",
        html: r##"<div contenteditable="true" aria-label="Editor">Hi</div>"##,
        tree: r##"
textbox "Editor" = "Hi" [focusable] {type}
"##,
    },
    Fixture {
        name: "the focused element",
        html: r##"<input aria-label="A"><script>document.querySelector("input").focus()</script>"##,
        tree: r##"
textbox "A" = "" [focusable focused] {type}
"##,
    },
    Fixture {
        name: "a modal dialog hides what is behind it",
        html: r##"<button>Behind</button><dialog><button>Pay</button></dialog>
       <script>document.querySelector("dialog").showModal()</script>"##,
        tree: r##"
button "Behind" [hidden focusable] {press}
dialog "" [modal]
  button "Pay" [focusable focused] {press}
"##,
    },
    Fixture {
        name: "an ARIA dialog named by its heading",
        html: r##"<div role="dialog" aria-modal="true" aria-labelledby="t"><h2 id="t">Payment</h2><button>Pay</button></div>"##,
        tree: r##"
dialog "Payment" [modal]
  heading "Payment"
  button "Pay" [focusable] {press}
"##,
    },
    Fixture {
        name: "menus",
        html: r##"<button aria-haspopup="menu" aria-expanded="true">File</button>
       <ul role="menu"><li role="menuitem">Open</li><li role="menuitem" aria-disabled="true">Save</li></ul>"##,
        tree: r##"
button "File" [focusable expanded] {press}
menu ""
  menuitem "Open" {press}
  menuitem "Save" [disabled] {press}
"##,
    },
    Fixture {
        name: "tabs",
        html: r##"<div role="tablist"><button role="tab" aria-selected="true">One</button>
       <button role="tab" aria-selected="false">Two</button></div>
       <div role="tabpanel" aria-label="One">Body</div>"##,
        tree: r##"
tablist ""
  tab "One" [focusable selected] {press}
  tab "Two" [focusable] {press}
tabpanel "One"
  text "Body"
"##,
    },
    Fixture {
        name: "details and summary",
        html: r##"<details open><summary>More</summary>Shown</details><details><summary>Less</summary>Folded</details>"##,
        tree: r##"
group ""
  button "More" [focusable expanded] {press}
  text "Shown"
group ""
  button "Less" [focusable] {press}
"##,
    },
    Fixture {
        name: "what is not rendered or is aria-hidden is left out",
        html: r##"<button style="display:none">A</button><button style="visibility:hidden">B</button>
       <div aria-hidden="true"><button>C</button></div><button hidden>D</button>
       <div style="visibility:hidden"><button style="visibility:visible">E</button></div>"##,
        tree: r##"
button "E" [focusable] {press}
"##,
    },
    Fixture {
        name: "a checkbox or radio hidden behind its label is seen where the label is",
        html: r##"<style>
          input { position: absolute; width: 1px; height: 1px; margin: -1px; clip-path: inset(50%) }
          label { position: relative }
          i { display: inline-block; width: 16px; height: 16px; border: 1px solid }
          .off { position: absolute; left: -999px }
          .sr { position: absolute; width: 1px; height: 1px; overflow: hidden }
          u::before { content: ""; display: inline-block; width: 16px; height: 16px; border: 1px solid }
          u.glyph::before { content: "\2610"; border: 0 }
        </style>
        <label><input type="checkbox"><i></i>Gift</label>
        <label><input type="radio" name="card">Visa</label>
        <input type="checkbox" id="wrap"><label for="wrap">Wrap</label>
        <label class="off"><input type="checkbox"><i></i>Off</label>
        <label><input type="checkbox" aria-label="Bare"></label>
        <input type="checkbox" aria-label="Lone">
        <label><input type="checkbox" aria-label="Told"><span class="sr">Told</span></label>
        <label><input type="checkbox" aria-label="Clear"><span style="opacity: 0">Clear</span></label>
        <label><input type="checkbox" aria-label="Kept"><i style="visibility: hidden; pointer-events: none"></i></label>
        <label><input type="checkbox" aria-label="Mute"><i aria-hidden="true"></i></label>
        <label><input type="checkbox" aria-label="Thin"><u></u></label>
        <label><input type="checkbox" aria-label="Glyph"><u class="glyph"></u></label>
        <label style="display: contents"><input type="checkbox">Flat</label>
        <label><input type="checkbox" aria-label="Part"><x-box></x-box></label>
        <label><input type="text" aria-label="Trap"><i></i></label>
        <script>
          customElements.define("x-box", class extends HTMLElement {
            constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML = "<div style='width:16px;height:16px;background:silver'></div>"; } });
        </script>"##,
        tree: r##"
checkbox "Gift" [focusable] {press}
text "Gift"
radio "Visa" [focusable] {press}
text "Visa"
checkbox "Wrap" [focusable] {press}
text "Wrap"
checkbox "Off" [hidden focusable] {press}
text "Off" [hidden]
checkbox "Bare" [hidden focusable] {press}
checkbox "Lone" [hidden focusable] {press}
checkbox "Told" [hidden focusable] {press}
text "Told"
checkbox "Clear" [hidden focusable] {press}
text "Clear" [hidden]
checkbox "Kept" [hidden focusable] {press}
checkbox "Mute" [focusable] {press}
checkbox "Thin" [focusable] {press}
checkbox "Glyph" [focusable] {press}
checkbox "Flat" [focusable] {press}
text "Flat"
checkbox "Part" [focusable] {press}
textbox "Trap" = "" [hidden focusable] {type}
"##,
    },
    Fixture {
        name: "a transparent checkbox or radio over the one a page draws is seen",
        html: r##"<style>
          label { position: relative; padding-left: 24px }
          input { position: absolute; left: 0; width: 20px; height: 20px; margin: 0; opacity: 0 }
          i { position: absolute; left: 0; width: 16px; height: 16px; border: 2px solid; border-radius: 50% }
          .pseudo::before { content: ""; position: absolute; left: 0; width: 16px; height: 16px; border: 1px solid }
        </style>
        <label><i></i><input type="radio" name="card">Visa</label>
        <label><i></i><input type="checkbox" checked>Gift</label>
        <label><i></i><input type="checkbox" style="pointer-events: none">Wrap</label>
        <div style="opacity: 0"><input type="checkbox" aria-label="Faded"></div>
        <label style="overflow: hidden"><input type="checkbox" aria-label="Gone" style="left: -99px"></label>
        <div style="position: relative; height: 20px"><input type="checkbox" aria-label="Covered"><b style="position: absolute; inset: 0; background: red"></b></div>
        <label class="pseudo"><input type="checkbox">Bow</label>
        <div style="position: relative; height: 20px"><i></i><input type="checkbox" aria-label="Under" style="pointer-events: none"><b style="position: absolute; inset: 0; background: red"></b></div>
        <div style="position: relative; height: 40px; background: gold"><input type="checkbox" aria-label="Shown on hover"><b>Row</b></div>
        <input aria-label="Trap">"##,
        tree: r##"
radio "Visa" [focusable] {press}
text "Visa"
checkbox "Gift" [focusable checked] {press}
text "Gift"
checkbox "Wrap" [focusable] {press}
text "Wrap"
checkbox "Faded" [hidden focusable] {press}
checkbox "Gone" [hidden focusable] {press}
checkbox "Covered" [hidden focusable] {press}
checkbox "Bow" [focusable] {press}
text "Bow"
checkbox "Under" [hidden focusable] {press}
checkbox "Shown on hover" [hidden focusable] {press}
text "Row"
textbox "Trap" = "" [hidden focusable] {type}
"##,
    },
    Fixture {
        name: "transparent and zero-size elements are hidden",
        html: r##"<button style="opacity:0">Ghost</button>
       <div style="opacity:0"><button>Deep ghost</button></div>
       <button style="width:0;height:0;padding:0;border:0;overflow:hidden">Tiny</button>"##,
        tree: r##"
button "Ghost" [hidden focusable] {press}
button "Deep ghost" [hidden focusable] {press}
button "Tiny" [hidden focusable] {press}
"##,
    },
    Fixture {
        name: "a button of which only an edge shows is seen",
        html: r##"<style>
          button { width: 156px; height: 46px; border: 0; background: navy }
          .low { position: fixed; bottom: -34px; left: 10px }
          .list { position: absolute; top: 0; left: 0; width: 200px; height: 60px; overflow: hidden }
          .list button { display: block; margin-top: 52px }
          .bar { position: fixed; bottom: 0; left: 200px; width: 200px; height: 40px; background: gold }
          .behind { position: fixed; bottom: -20px; left: 210px }
          .slides { position: absolute; top: 100px; left: 0; width: 156.4px; overflow: hidden; display: flex }
          .slides button { flex: none }
        </style>
        <button class="low">Below the window</button>
        <div class="list"><button>Below the list</button></div>
        <button class="behind">Behind the bar</button><div class="bar"></div>
        <div class="slides"><button>First slide</button><button>Next slide</button></div>"##,
        tree: r##"
button "Below the window" [focusable] {press}
button "Below the list" [focusable] {press}
button "Behind the bar" [hidden focusable] {press}
button "First slide" [focusable] {press}
button "Next slide" [hidden focusable] {press}
"##,
    },
    Fixture {
        name: "text under a link stretched over its card is seen",
        html: r##"<style>
          article { position: relative; width: 200px }
          a::after { content: ""; position: absolute; inset: 0 }
        </style>
        <article><h2><a href="/tee">Tee</a></h2><p>12.50</p></article>"##,
        tree: r##"
article ""
  heading "Tee"
    link "Tee" [focusable] {press}
  paragraph ""
    text "12.50"
"##,
    },
    Fixture {
        name: "only what paints something hides what it covers",
        html: r##"<style>
          div { position: relative; width: 200px; height: 20px }
          div > i { position: absolute; inset: 0 }
          div > .link { inset: auto 0 0 150px; background: red }
          .link::after { content: ""; position: absolute; inset: 0 0 0 -150px }
          .badge::before { content: ""; position: absolute; inset: 0; background: gold }
        </style>
        <div><b>clear</b><i></i></div>
        <div><b>faded</b><i style="background: red; opacity: 0"></i></div>
        <div><b>dimmed</b><i style="background: rgb(0 0 0 / 50%)"></i></div>
        <div><b>badged</b><i class="badge"></i></div>
        <div><b>pictured</b><i style="background-image: linear-gradient(red, blue)"></i></div>
        <div><b>both</b><i style="background: red"></i><i></i></div>
        <div><b>shaded</b><i style="box-shadow: inset 0 0 0 50px red"></i></div>
        <div><b>framed</b><i style="border: 10px solid red"></i></div>
        <div><b>measured</b><progress aria-hidden="true" style="position: absolute; inset: 0; width: 100%"></progress></div>
        <div><b>linked</b><i class="link"></i></div>"##,
        tree: r##"
text "clear"
text "faded"
text "dimmed" [hidden]
text "badged" [hidden]
text "pictured" [hidden]
text "both" [hidden]
text "shaded" [hidden]
text "framed" [hidden]
text "measured" [hidden]
text "linked"
"##,
    },
    Fixture {
        name: "what is slotted and what is in the shadow root cover each other",
        html: r##"<style>x-card { display: block; position: relative; width: 200px; height: 20px }</style>
        <x-card id="over"><i style="position: absolute; inset: 0; z-index: 1; background: red"></i></x-card>
        <x-card id="under"><b style="position: absolute; z-index: 1">slotted</b></x-card>
        <script>
          const layer = (z, bg) => `<i style="position: absolute; inset: 0; z-index: ${z}; background: ${bg}"></i>`;
          over.attachShadow({ mode: "open" }).innerHTML = `<b>shadow</b><slot></slot>${layer(2, "none")}`;
          under.attachShadow({ mode: "open" }).innerHTML = `${layer(0, "white")}<slot></slot>${layer(2, "none")}`;
        </script>"##,
        tree: r##"
text "shadow" [hidden]
text "slotted"
"##,
    },
    Fixture {
        name: "an element covered by another is hidden",
        html: r##"<button>Under</button><div style="position:fixed;inset:0;background:white"></div>"##,
        tree: r##"
button "Under" [hidden focusable] {press}
"##,
    },
    Fixture {
        name: "an element scrolled out of view is not hidden",
        html: r##"<div style="height:2000px"></div><button>Far</button>"##,
        tree: r##"
button "Far" [focusable] {press}
"##,
    },
    Fixture {
        name: "an element that peeks out only beside the scrollbar is not hidden",
        html: r##"<div style="width:300vw;height:1px"></div>
       <button style="position:absolute;left:10px;top:calc(100vh - 25px);height:40px">Low</button>"##,
        tree: r##"
button "Low" [focusable] {press}
"##,
    },
    Fixture {
        name: "in standards mode too, an element beside the scrollbar is not hidden",
        html: r##"<!doctype html><div style="width:300vw;height:1px"></div>
       <button style="position:absolute;left:10px;top:calc(100vh - 25px);height:40px">Low</button>"##,
        tree: r##"
button "Low" [focusable] {press}
"##,
    },
    Fixture {
        name: "open shadow roots and slotted content are in the tree",
        html: r##"<script>customElements.define("x-card", class extends HTMLElement {
    constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML =
      '<h2>Card</h2><slot></slot><label for="q">Qty</label><input id="q" type="number"><button>Buy</button>'; }
  });</script><x-card><span>Slotted</span></x-card>"##,
        tree: r##"
heading "Card"
text "Slotted"
text "Qty"
spinbutton "Qty" = "" [focusable] {type}
button "Buy" [focusable] {press}
"##,
    },
    Fixture {
        name: "a link that wraps across lines is not hidden",
        html: r##"<p style="width:200px;font:20px/30px monospace;margin:0">aaaaaaaaaaaaa <a href="#">go home</a> bbbbbbbbbbbbbbbbbbbbbbbbbbbb</p>"##,
        tree: r##"
paragraph ""
  text "aaaaaaaaaaaaa"
  link "go home" [focusable] {press}
  text "bbbbbbbbbbbbbbbbbbbbbbbbbbbb"
"##,
    },
    Fixture {
        name: "pointer-events: none does not hide",
        html: r##"<button style="pointer-events:none">Save</button><p><span style="pointer-events:none">Label text</span></p>"##,
        tree: r##"
button "Save" [focusable] {press}
paragraph ""
  text "Label text"
"##,
    },
    Fixture {
        name: "text slotted into a shadow root is not hidden",
        html: r##"<my-el>Slotted text</my-el><script>customElements.define("my-el", class extends HTMLElement {
        constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML = "<slot></slot>"; } });</script>"##,
        tree: r##"
text "Slotted text"
"##,
    },
    Fixture {
        name: "password values are masked",
        html: r##"<input type="password" aria-label="Password" value="s3cret">"##,
        tree: r##"
textbox "Password" = "••••••" [focusable] {type}
"##,
    },
    Fixture {
        name: "labels name controls from images, aria-label and blocks",
        html: r##"<label><img alt="Search" width="8" height="8"> <input></label>
       <label><div>First</div><div>Name</div><input></label>"##,
        tree: r##"
img "Search"
textbox "Search" = "" [focusable] {type}
text "First"
text "Name"
textbox "First Name" = "" [focusable] {type}
"##,
    },
    Fixture {
        name: "aria-labelledby skips an empty aria-label on the referenced element",
        html: r##"<span id="l" aria-label="">Quantity</span><input aria-labelledby="l">"##,
        tree: r##"
text "Quantity"
textbox "Quantity" = "" [focusable] {type}
"##,
    },
    Fixture {
        name: "display: contents keeps an element's role",
        html: r##"<ul style="display:contents"><li>One</li></ul><button style="display:contents">Go</button>"##,
        tree: r##"
list ""
  listitem ""
    text "One"
button "Go" [focusable] {press}
"##,
    },
    Fixture {
        name: "content clipped by an overflow container is hidden",
        html: r##"<div style="width:400px;overflow:hidden"><div style="display:flex;width:1200px">
        <button style="width:400px;flex:none">Slide1</button>
        <button style="width:400px;flex:none">Slide2</button>
        <button style="width:400px;flex:none">Slide3</button></div></div>"##,
        tree: r##"
button "Slide1" [focusable] {press}
button "Slide2" [hidden focusable] {press}
button "Slide3" [hidden focusable] {press}
"##,
    },
    Fixture {
        name: "content placed off the page is hidden",
        html: r##"<a href="#main" style="position:absolute;left:-10000px">Skip</a>"##,
        tree: r##"
link "Skip" [hidden focusable] {press}
"##,
    },
    Fixture {
        name: "hidden=until-found content is left out",
        html: r##"<div hidden="until-found"><button>Btn</button></div><p>Seen</p>"##,
        tree: r##"
paragraph ""
  text "Seen"
"##,
    },
    Fixture {
        name: "inert content is left out, as in the browser's own tree",
        html: r##"<div inert><button>Off</button></div><p>On</p>"##,
        tree: r##"
paragraph ""
  text "On"
"##,
    },
    Fixture {
        name: "file and list inputs",
        html: r##"<input type="file" aria-label="Upload"><input list="d" aria-label="City"><datalist id="d"><option>Paris</option></datalist>"##,
        tree: r##"
button "Upload" [focusable] {press}
combobox "City" = "" [focusable] {type}
"##,
    },
    Fixture {
        name: "generated content counts toward names",
        html: r##"<style>.search::before{content:"Search"}</style><button class="search"></button>"##,
        tree: r##"
button "Search" [focusable] {press}
"##,
    },
    Fixture {
        name: "a header inside a shadow root's article is not a banner",
        html: r##"<x-post></x-post><script>customElements.define("x-post", class extends HTMLElement {
          constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML = "<article><header>By Ada</header></article>"; } });</script>"##,
        tree: r##"
article ""
  text "By Ada"
"##,
    },
    Fixture {
        name: "text that matches unrendered text is still visible",
        html: r##"<title>Acme</title><div>Acme</div><p><span hidden>Save</span>Save</p>
        <p><span style="visibility:hidden">Go</span>Go</p>"##,
        tree: r##"
text "Acme"
paragraph ""
  text "Save"
paragraph ""
  text "Go"
"##,
    },
    Fixture {
        name: "unnamed controls are still in the tree",
        html: r##"<div contenteditable="true">Hi</div><input type="file">"##,
        tree: r##"
textbox "" = "Hi" [focusable] {type}
button "" [focusable] {press}
"##,
    },
    Fixture {
        name: "date and colour inputs are textboxes",
        html: r##"<label>When <input type="date"></label><input type="color" aria-label="Tint">"##,
        tree: r##"
text "When"
textbox "When" = "" [focusable] {type}
textbox "Tint" = "#000000" [focusable] {type}
"##,
    },
    Fixture {
        name: "a named div keeps its name; a title names a span",
        html: r##"<div aria-label="Card">Body</div><span title="Tip">i</span>"##,
        tree: r##"
generic "Card"
  text "Body"
generic "Tip"
  text "i"
"##,
    },
    Fixture {
        name: "an inline svg is an image or a graphics document",
        html: r##"<svg width="20" height="20" role="img" aria-label="Logo"><rect width="20" height="20"/></svg><svg width="20" height="20" aria-label="Mark"><rect width="20" height="20"/></svg>"##,
        tree: r##"
img "Logo"
graphics-document "Mark"
"##,
    },
    Fixture {
        name: "an iframe is a node of its own",
        html: r##"<iframe title="Ad" srcdoc="<p>x</p>"></iframe>"##,
        tree: r##"
iframe "Ad" [focusable]
  document ""
    paragraph ""
      text "x"
"##,
    },
    Fixture {
        name: "an unnamed form is not a landmark",
        html: r##"<form><button>Send</button></form><form aria-label="Search"><input aria-label="Query"></form>"##,
        tree: r##"
button "Send" [focusable] {press}
form "Search"
  textbox "Query" = "" [focusable] {type}
"##,
    },
    Fixture {
        name: "a figure is named by its caption",
        html: r##"<figure><img alt="Cat" src="data:image/gif;base64,R0lGODlhAQABAAAAACw="><figcaption>A cat</figcaption></figure>"##,
        tree: r##"
figure "A cat"
  img "Cat"
  text "A cat"
"##,
    },
    Fixture {
        name: "a table without headers is still a table",
        html: r##"<table><tr><td>One</td></tr></table>"##,
        tree: r##"
table ""
  rowgroup ""
    row "One"
      cell "One"
"##,
    },
    Fixture {
        name: "names fold non-breaking spaces and trim aria-labels",
        html: "<button>Pay\u{a0}now</button><button aria-label=\"  x  y \">Z</button>",
        tree: r##"
button "Pay now" [focusable] {press}
button "x y" [focusable] {press}
"##,
    },
    Fixture {
        name: "a container whose centre is covered is not hidden",
        html: r##"<main style="height:400px"><h1>Top</h1></main>
       <div style="position:fixed;left:0;right:0;top:150px;height:100px;background:white"></div>"##,
        tree: r##"
main ""
  heading "Top"
"##,
    },
];

#[tokio::test]
async fn every_fixture_produces_its_expected_tree() {
    let Some(page) = Page::launch().await else {
        return;
    };
    assert!(
        FIXTURES.len() >= 30,
        "the plan asks for at least 30 patterns"
    );
    let mut failures = Vec::new();
    for f in FIXTURES {
        page.load(f.html).await;
        // A frame in it has loaded by then too.
        page.eval(
            "if (document.readyState !== 'complete') await new Promise((r) => addEventListener('load', r))",
        )
        .await;
        let (_, root) = within(page.tree.snapshot()).await.unwrap();
        let got = outline_children(&root);
        let want = expected(f, page.browser.kind()).trim_matches('\n');
        if got != want {
            failures.push(format!("{}\n--- want\n{want}\n--- got\n{got}\n", f.name));
        }
    }
    page.close().await;
    assert!(
        failures.is_empty(),
        "{} of {} fixtures differ:\n\n{}",
        failures.len(),
        FIXTURES.len(),
        failures.join("\n")
    );
}

#[tokio::test]
async fn the_root_is_the_document_covering_the_viewport() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load(
        r#"<title>Checkout</title>
        <button style="position:absolute;left:10px;top:20px;width:100px;height:30px">B</button>"#,
    )
    .await;
    let (version, root) = within(page.tree.snapshot()).await.unwrap();
    assert!(version >= 1);
    assert_eq!(root.id, "n0");
    assert_eq!(root.role, "document");
    assert_eq!(root.name, "Checkout");
    assert_eq!(root.owner, Some(spul_protocol::protocol::Owner::Page));
    assert_eq!(
        (
            root.bounds.x,
            root.bounds.y,
            root.bounds.width,
            root.bounds.height
        ),
        (0.0, 0.0, 800.0, 600.0)
    );
    let b = find(&root, "button", "B").unwrap();
    assert_eq!(
        (b.bounds.x, b.bounds.y, b.bounds.width, b.bounds.height),
        (10.0, 20.0, 100.0, 30.0)
    );
    page.close().await;
}

#[tokio::test]
async fn the_root_covers_the_viewport_without_its_scrollbars() {
    let Some(page) = Page::launch().await else {
        return;
    };
    // Wider and taller than the window, so classic scrollbars take room.
    // Overlay scrollbars (Firefox here) take none, and there the two sizes
    // agree either way: this catches Chrome, whose scrollbars are classic.
    page.load(r#"<!doctype html><div style="width:300vw;height:300vh"></div>"#)
        .await;
    let (_, root) = within(page.tree.snapshot()).await.unwrap();
    let width: f64 = page
        .eval_value("document.documentElement.clientWidth")
        .await
        .parse()
        .unwrap();
    let height: f64 = page
        .eval_value("document.documentElement.clientHeight")
        .await
        .parse()
        .unwrap();
    // A point on a scrollbar is not in view: the root's box is where the
    // page can be seen, so actions scroll a target out from under them.
    assert_eq!((root.bounds.width, root.bounds.height), (width, height));
    page.close().await;
}

#[tokio::test]
async fn ids_are_stable_while_the_element_lives() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<button>A</button><button>B</button>").await;
    let (_, first) = within(page.tree.snapshot()).await.unwrap();
    let (_, again) = within(page.tree.snapshot()).await.unwrap();
    assert_eq!(first, again);
    page.close().await;
}

#[tokio::test]
async fn hit_testing_returns_the_deepest_node() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load(
        r#"<button style="position:absolute;left:0;top:0;width:100px;height:40px"><span>Pay</span></button>
        <x-card style="position:absolute;left:0;top:100px"></x-card>
        <script>customElements.define("x-card", class extends HTMLElement {
          constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML = "<button>Buy</button>"; } });</script>"#,
    )
    .await;
    let (_, root) = within(page.tree.snapshot()).await.unwrap();
    let pay = find(&root, "button", "Pay").unwrap();
    assert_eq!(
        within(page.tree.hit_test(50.0, 20.0)).await.unwrap(),
        Some(pay.id.clone())
    );
    let buy = find(&root, "button", "Buy").unwrap();
    let (x, y) = centre(buy);
    assert_eq!(
        within(page.tree.hit_test(x, y)).await.unwrap(),
        Some(buy.id.clone()),
        "into shadow roots"
    );
    assert_eq!(
        within(page.tree.hit_test(700.0, 500.0)).await.unwrap(),
        Some(root.id.clone())
    );
    assert_eq!(
        within(page.tree.hit_test(-5.0, 9000.0)).await.unwrap(),
        None
    );
    page.close().await;
}

#[tokio::test]
async fn hit_testing_finds_text_that_has_no_element_of_its_own() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load(
        r#"<body style="margin:0"><div style="width:300px;height:40px">Plain</div>
        <ul><li id="oak"></li></ul><x-card>Slotted</x-card>
        <div style="position:absolute;left:0;top:200px;width:300px">Under</div>
        <div style="position:absolute;left:0;top:200px;width:300px;height:40px;background:white"></div>
        <script>
          oak.append("Oak ", "board");
          customElements.define("x-card", class extends HTMLElement {
            constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML = "<div><slot></slot></div>"; } });
        </script>"#,
    )
    .await;
    let (_, root) = within(page.tree.snapshot()).await.unwrap();
    for name in ["Plain", "Oak board", "Slotted"] {
        let text = find(&root, "text", name).unwrap();
        let (x, y) = centre(text);
        assert_eq!(
            within(page.tree.hit_test(x, y)).await.unwrap(),
            Some(text.id.clone()),
            "{name}"
        );
    }
    // Beside the text, and where something covers it, it is not hit.
    assert_eq!(
        within(page.tree.hit_test(250.0, 10.0)).await.unwrap(),
        Some(root.id.clone())
    );
    let (x, y) = centre(find(&root, "text", "Under").unwrap());
    assert_eq!(
        within(page.tree.hit_test(x, y)).await.unwrap(),
        Some(root.id.clone())
    );
    page.close().await;
}

/// The diffs the probe sent after `version`, until one reaches a version at
/// least `until`.
async fn diffs_after(page: &Page, version: u64) -> Vec<TreeDiff> {
    let mut out = Vec::new();
    loop {
        match within(page.next_message()).await.unwrap() {
            ProbeMessage::TreeDiff { diff } if diff.from_version >= version => {
                out.push(diff);
                return out;
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn an_added_element_sends_an_add_op_with_the_next_version() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<ul><li>Socks</li></ul>").await;
    let (v, _) = within(page.tree.snapshot()).await.unwrap();
    page.eval(r#"const li = document.createElement("li"); li.textContent = "Shoes"; document.querySelector("ul").append(li)"#).await;
    let d = diffs_after(&page, v).await.remove(0);
    assert_eq!((d.from_version, d.to_version), (v, v + 1));
    let adds = d
        .ops
        .iter()
        .filter(|o| matches!(o, TreeOp::Add { .. }))
        .count();
    assert_eq!(adds, 1, "{d:?}");
    assert!(
        d.ops.iter().all(|o| !matches!(o, TreeOp::Remove { .. })),
        "{d:?}"
    );
    page.close().await;
}

#[tokio::test]
async fn a_changed_attribute_sends_a_change_op() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<button>Pay</button>").await;
    let (v, root) = within(page.tree.snapshot()).await.unwrap();
    let pay = find(&root, "button", "Pay").unwrap().id.clone();
    page.eval(r#"document.querySelector("button").setAttribute("disabled", "")"#)
        .await;
    let d = diffs_after(&page, v).await.remove(0);
    let states = d.ops.iter().find_map(|o| match o {
        TreeOp::Change { id, fields } if *id == pay => fields.states.clone(),
        _ => None,
    });
    assert_eq!(states, Some(vec!["disabled".to_string()]), "{d:?}");
    page.close().await;
}

/// React and Vue keep a text node for each value in a sentence, so that they
/// can change one without the rest.
#[tokio::test]
async fn a_sentence_in_several_text_nodes_is_one_text_that_changes() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<p></p>").await;
    page.eval(r#"document.querySelector("p").append("Added ", "2", " ", "mugs", ".")"#)
        .await;
    let (v, root) = within(page.tree.snapshot()).await.unwrap();
    assert_eq!(
        outline_children(&root),
        "paragraph \"\"\n  text \"Added 2 mugs.\""
    );
    let text = find(&root, "text", "Added 2 mugs.").unwrap();
    let paragraph = find(&root, "paragraph", "").unwrap();
    assert!(
        text.bounds.width > 50.0 && text.bounds.width <= paragraph.bounds.width,
        "the box covers the whole sentence: {:?}",
        text.bounds
    );
    let id = text.id.clone();
    page.eval(r#"document.querySelector("p").childNodes[1].data = "3""#)
        .await;
    let d = diffs_after(&page, v).await.remove(0);
    let name = d.ops.iter().find_map(|o| match o {
        TreeOp::Change { id: at, fields } if *at == id => fields.name.clone(),
        _ => None,
    });
    assert_eq!(name.as_deref(), Some("Added 3 mugs."), "{d:?}");
    page.close().await;
}

#[tokio::test]
async fn typing_sends_the_new_value() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load(r#"<input aria-label="Name" autofocus>"#).await;
    page.eval(r#"document.querySelector("input").focus()"#)
        .await;
    let (v, _) = within(page.tree.snapshot()).await.unwrap();
    page.type_text("Ada").await;
    // No snapshot in between: a snapshot flushes and would send a diff
    // itself. The probe must notice the input on its own.
    let mut version = v;
    loop {
        let d = diffs_after(&page, version).await.remove(0);
        version = d.to_version;
        let typed = d.ops.iter().any(|o| {
            matches!(o, TreeOp::Change { fields, .. } if fields.value.as_deref() == Some("Ada"))
        });
        if typed {
            break;
        }
    }
    page.close().await;
}

#[tokio::test]
async fn a_removed_element_sends_a_remove_op() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<p>Keep</p><button>Gone</button>").await;
    let (v, root) = within(page.tree.snapshot()).await.unwrap();
    let gone = find(&root, "button", "Gone").unwrap().id.clone();
    page.eval(r#"document.querySelector("button").remove()"#)
        .await;
    let d = diffs_after(&page, v).await.remove(0);
    assert_eq!(d.ops, vec![TreeOp::Remove { id: gone }]);
    page.close().await;
}

#[tokio::test]
async fn late_content_arrives_as_a_diff() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<main></main>").await;
    let (v, _) = within(page.tree.snapshot()).await.unwrap();
    // The page's own timer adds the content after the script returns.
    page.eval(
        r#"setTimeout(() => {
          document.querySelector("main").innerHTML = "<h1>Order confirmed</h1>";
        }, 200)"#,
    )
    .await;
    let d = diffs_after(&page, v).await.remove(0);
    let added = d.ops.iter().find_map(|o| match o {
        TreeOp::Add { node, .. } => Some(node.name.clone()),
        _ => None,
    });
    assert_eq!(added.as_deref(), Some("Order confirmed"), "{d:?}");
    page.close().await;
}

#[tokio::test]
async fn a_change_nobody_can_perceive_moves_no_version() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<button>Pay</button>").await;
    let (v, _) = within(page.tree.snapshot()).await.unwrap();
    page.eval(r#"document.querySelector("button").setAttribute("data-x", "1"); await new Promise((r) => setTimeout(r, 200))"#).await;
    let (after, _) = within(page.tree.snapshot()).await.unwrap();
    assert_eq!(after, v);
    page.close().await;
}

#[tokio::test]
async fn hovering_that_reveals_content_sends_a_diff() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load(
        r##"<style>#m{display:none} #h:hover #m{display:block}</style>
        <div id="h" style="width:200px;height:50px"><button>Menu</button><a id="m" href="#">Open</a></div>"##,
    )
    .await;
    let (v, _) = within(page.tree.snapshot()).await.unwrap();
    page.move_pointer(20, 20).await;
    let d = diffs_after(&page, v).await.remove(0);
    assert!(format!("{d:?}").contains("\"Open\""), "{d:?}");
    page.close().await;
}

#[tokio::test]
async fn scrolling_inside_a_shadow_root_sends_a_diff() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load(
        r#"<x-s></x-s><script>customElements.define("x-s", class extends HTMLElement {
          constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML =
            '<div id="s" style="height:50px;overflow:auto"><button style="display:block;height:50px">A</button><button style="display:block;height:50px">B</button></div>'; } });</script>"#,
    )
    .await;
    let (v, _) = within(page.tree.snapshot()).await.unwrap();
    page.eval(r#"document.querySelector("x-s").shadowRoot.getElementById("s").scrollTop = 50"#)
        .await;
    let d = diffs_after(&page, v).await;
    assert!(!d.is_empty());
    page.close().await;
}

#[tokio::test]
async fn diffs_applied_in_order_by_the_daemon_store_rebuild_the_latest_tree() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<ul><li>A</li><li>B</li><li>C</li></ul><button>Go</button>")
        .await;
    let (v, root) = within(page.tree.snapshot()).await.unwrap();
    let mut store = TreeStore::new(v, root).unwrap();
    page.eval(
        r#"const tick = () => new Promise((r) => setTimeout(r, 30));
        const ul = document.querySelector("ul");
        ul.append(ul.firstElementChild); await tick();
        document.querySelector("button").textContent = "Stop"; await tick();
        ul.insertAdjacentHTML("afterbegin", "<li>Z <button>x</button></li>"); await tick();
        ul.children[2].remove(); await tick();"#,
    )
    .await;
    let (last_version, last) = within(page.tree.snapshot()).await.unwrap();
    while store.version() < last_version {
        if let ProbeMessage::TreeDiff { diff } = within(page.next_message()).await.unwrap() {
            if diff.from_version >= store.version() {
                store.apply(&diff).unwrap();
            }
        }
    }
    assert_eq!(store.root(), &last);
    page.close().await;
}

#[tokio::test]
async fn only_the_top_level_document_sends_diffs() {
    let Some(page) = Page::launch().await else {
        return;
    };
    // Frames share the probe channel, and their diffs could not be told
    // apart from the page's.
    page.load(r#"<p>Top</p><iframe srcdoc="<button>In</button>"></iframe>"#)
        .await;
    page.eval(r#"await new Promise((r) => frames[0].document.readyState === "complete" ? r() : frames[0].addEventListener("load", r))"#)
        .await;
    let (v, root) = within(page.tree.snapshot()).await.unwrap();
    assert!(format!("{root:?}").contains("\"In\""), "{root:?}");
    page.eval(
        r#"frames[0].document.querySelector("button").textContent = "Out"; await new Promise((r) => setTimeout(r, 50)); document.querySelector("p").textContent = "Changed""#,
    )
    .await;
    let d = diffs_after(&page, v).await;
    assert_eq!(d.len(), 1, "{d:?}");
    assert!(!format!("{d:?}").contains("Out"), "{d:?}");
    page.close().await;
}

#[tokio::test]
async fn showing_an_element_does_not_churn_its_siblings() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load(r#"<nav aria-owns="x"><button id="b" hidden>B</button></nav><span id="x">Owned</span><p>a <span hidden id="h">x</span> b</p>"#)
        .await;
    let (v, _) = within(page.tree.snapshot()).await.unwrap();
    page.eval(r#"document.getElementById("b").hidden = false; document.getElementById("h").hidden = false"#).await;
    let d = diffs_after(&page, v).await.remove(0);
    assert!(
        d.ops.iter().all(|o| !matches!(o, TreeOp::Remove { .. })),
        "only additions expected: {d:?}"
    );
    page.close().await;
}

/// Browsers the cross-check spreads the fixtures over. Each question is
/// a round trip to a browser, so several browsers finish sooner.
const CROSS_CHECK_PAGES: usize = 4;

/// The unexplained disagreements in every `CROSS_CHECK_PAGES`th fixture,
/// starting at `first`, or `None` without a browser.
async fn unexplained_from(first: usize) -> Option<Vec<String>> {
    let page = Page::launch().await?;
    let mut unexplained = Vec::new();
    for f in FIXTURES.iter().skip(first).step_by(CROSS_CHECK_PAGES) {
        page.load(f.html).await;
        let (_, root) = within(page.tree.snapshot()).await.unwrap();
        let found = within(cross_check(
            page.browser.bidi(),
            page.browser.context(),
            page.browser.kind(),
            &root,
        ))
        .await
        .unwrap();
        for d in found.into_iter().filter(|d| d.explained.is_none()) {
            unexplained.push(format!("{}: {d:?}", f.name));
        }
    }
    page.close().await;
    Some(unexplained)
}

#[tokio::test]
async fn every_fixture_agrees_with_the_browsers_own_tree_or_says_why_not() {
    let found = futures_util::future::join_all((0..CROSS_CHECK_PAGES).map(unexplained_from)).await;
    let Some(found) = found.into_iter().collect::<Option<Vec<_>>>() else {
        return;
    };
    let unexplained: Vec<String> = found.into_iter().flatten().collect();
    assert!(
        unexplained.is_empty(),
        "unexplained disagreements:\n{}",
        unexplained.join("\n")
    );
}

#[tokio::test]
async fn the_cross_check_reports_known_differences_with_their_reason() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load(r#"<div contenteditable="true" aria-label="Editor">Hi</div><div aria-hidden="true"><button>Gone</button></div>"#)
        .await;
    let (_, root) = within(page.tree.snapshot()).await.unwrap();
    let found = within(cross_check(
        page.browser.bidi(),
        page.browser.context(),
        page.browser.kind(),
        &root,
    ))
    .await
    .unwrap();
    let editor = find(&root, "textbox", "Editor").unwrap();
    assert!(
        found.iter().any(|d| d.difference == Difference::OnlyInProbe
            && d.node.as_ref() == Some(&editor.id)
            && d.explained.is_some()),
        "{found:?}"
    );
    let gone: Vec<_> = found.iter().filter(|d| d.name == "Gone").collect();
    match page.browser.kind() {
        // Chrome's locator still matches aria-hidden content; the probe
        // knows why.
        BrowserKind::Chrome | BrowserKind::Edge => assert!(
            gone.iter()
                .any(|d| d.difference == Difference::OnlyInBrowser && d.explained.is_some()),
            "{found:?}"
        ),
        // Firefox's leaves it out, as the probe does.
        BrowserKind::Firefox => assert!(gone.is_empty(), "{found:?}"),
    }
    page.close().await;
}

#[tokio::test]
async fn the_cross_check_catches_a_tree_that_is_wrong() {
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<button>Pay</button><a href=\"#\">Home</a>")
        .await;
    let (_, mut root) = within(page.tree.snapshot()).await.unwrap();
    // Corrupt the tree as a buggy probe might: a wrong role and a wrong name.
    root.children[0].role = "link".into();
    root.children[1].name = "Away".into();
    let found = within(cross_check(
        page.browser.bidi(),
        page.browser.context(),
        page.browser.kind(),
        &root,
    ))
    .await
    .unwrap();
    let unexplained: Vec<_> = found.iter().filter(|d| d.explained.is_none()).collect();
    assert!(
        unexplained
            .iter()
            .any(|d| d.difference == Difference::OnlyInBrowser && d.role == "button"),
        "{found:?}"
    );
    assert!(
        unexplained
            .iter()
            .any(|d| d.difference == Difference::Name && d.name == "Away"),
        "{found:?}"
    );
    page.close().await;
}

/// Cross-checks `root` after `corrupt` changes it as a buggy probe might,
/// and returns the disagreements nobody explained.
async fn unexplained_after(
    page: &Page,
    html: &str,
    corrupt: impl FnOnce(&mut Node),
) -> Vec<Disagreement> {
    page.load(html).await;
    let (_, mut root) = within(page.tree.snapshot()).await.unwrap();
    corrupt(&mut root);
    let found = within(cross_check(
        page.browser.bidi(),
        page.browser.context(),
        page.browser.kind(),
        &root,
    ))
    .await
    .unwrap();
    found
        .into_iter()
        .filter(|d| d.explained.is_none())
        .collect()
}

#[tokio::test]
async fn known_departures_do_not_excuse_a_wrong_role() {
    let Some(page) = Page::launch().await else {
        return;
    };
    let cases: &[(&str, &str)] = &[
        (r#"<input type="date" aria-label="When">"#, "button"),
        (r#"<details><summary>More</summary>x</details>"#, "link"),
        (r#"<input type="file" aria-label="Upload">"#, "link"),
        (
            r#"<div contenteditable="true" aria-label="Editor">Hi</div>"#,
            "button",
        ),
        (r#"<iframe title="Ad" srcdoc="x"></iframe>"#, "button"),
        // Cases that Firefox's own differences touch.
        (r#"<input type="password" aria-label="Secret">"#, "button"),
        (
            r#"<img alt="Cat" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=">"#,
            "button",
        ),
        (
            r#"<x-a></x-a><script>customElements.define("x-a", class extends HTMLElement {
              constructor() { super(); this.attachShadow({ mode: "open" }).innerHTML = "<button>Buy</button>"; } });</script>"#,
            "link",
        ),
    ];
    let mut missed = Vec::new();
    for (html, role) in cases {
        let found =
            unexplained_after(&page, html, |root| root.children[0].role = (*role).into()).await;
        if !found
            .iter()
            .any(|d| d.role == *role && d.difference == Difference::OnlyInProbe)
        {
            missed.push(format!("{html} as {role}: {found:?}"));
        }
    }
    page.close().await;
    assert!(missed.is_empty(), "explained away:\n{}", missed.join("\n"));
}

#[tokio::test]
async fn a_role_lost_to_generic_is_never_explained() {
    let Some(page) = Page::launch().await else {
        return;
    };
    let found = unexplained_after(&page, "<button>Pay</button>", |root| {
        root.children[0].role = "generic".into();
    })
    .await;
    page.close().await;
    assert!(
        found
            .iter()
            .any(|d| d.difference == Difference::OnlyInBrowser && d.role == "button"),
        "{found:?}"
    );
}

#[tokio::test]
async fn a_list_items_marker_does_not_excuse_a_wrong_name() {
    let Some(page) = Page::launch().await else {
        return;
    };
    let found = unexplained_after(
        &page,
        r#"<ul role="menu"><li role="menuitem">Open</li></ul>"#,
        |root| root.children[0].children[0].name = "Close".into(),
    )
    .await;
    page.close().await;
    assert!(
        found
            .iter()
            .any(|d| d.difference == Difference::Name && d.name == "Close"),
        "{found:?}"
    );
}

#[tokio::test]
async fn content_behind_a_modal_must_be_hidden() {
    let Some(page) = Page::launch().await else {
        return;
    };
    let html = r#"<button>Behind</button><dialog><p>Hi</p></dialog>
        <script>document.querySelector("dialog").showModal()</script>"#;
    let found = unexplained_after(&page, html, |root| {
        let behind = root
            .children
            .iter_mut()
            .find(|n| n.name == "Behind")
            .unwrap();
        behind.states.retain(|s| s != "hidden");
    })
    .await;
    page.close().await;
    assert!(
        found
            .iter()
            .any(|d| d.name == "Behind" && d.difference == Difference::OnlyInProbe),
        "{found:?}"
    );
}

#[tokio::test]
async fn the_cross_check_catches_a_lost_name() {
    let Some(page) = Page::launch().await else {
        return;
    };
    let found = unexplained_after(
        &page,
        r##"<button>Pay</button><a href="#">Home</a>"##,
        |root| {
            for n in &mut root.children {
                n.name.clear();
            }
        },
    )
    .await;
    page.close().await;
    for role in ["button", "link"] {
        assert!(
            found
                .iter()
                .any(|d| d.role == role && d.difference == Difference::Name),
            "{role}: {found:?}"
        );
    }
}

#[tokio::test]
async fn the_cross_check_asks_about_roles_the_probe_never_reported() {
    let Some(page) = Page::launch().await else {
        return;
    };
    let html = r#"<div role="toolbar" aria-label="Tools"><button>Cut</button></div>
        <ul role="tree" aria-label="Files"><li role="treeitem">a</li></ul>
        <div role="alert">Saved</div><meter value="1" aria-label="Level"></meter>"#;
    let found = unexplained_after(&page, html, |root| {
        root.children.retain(|n| n.role == "button");
        fn keep(n: &mut Node) {
            n.children.retain(|c| c.role == "button");
            n.children.iter_mut().for_each(keep);
        }
        keep(root);
    })
    .await;
    page.close().await;
    for role in ["toolbar", "tree", "treeitem", "alert", "meter"] {
        assert!(
            found
                .iter()
                .any(|d| d.role == role && d.difference == Difference::OnlyInBrowser),
            "{role}: {found:?}"
        );
    }
}

#[tokio::test]
async fn the_probe_hook_keeps_the_latest_tree_version_for_other_probes() {
    // The idle probe reports the tree version with each idle signal; it
    // reads it from the shared hook, which follows the diffs sent.
    let Some(page) = Page::launch().await else {
        return;
    };
    page.load("<ul><li>Socks</li></ul>").await;
    let (v, _) = within(page.tree.snapshot()).await.unwrap();
    page.eval(r#"const li = document.createElement("li"); li.textContent = "Shoes"; document.querySelector("ul").append(li)"#).await;
    let d = diffs_after(&page, v).await.remove(0);
    assert_eq!(
        page.eval_value("globalThis.__spulProbe.version").await,
        d.to_version.to_string()
    );
    page.close().await;
}
