// How the live view looks: the website's colours (site/src/styles/theme.css),
// each pair light, then dark. Marigold is the ground of the bar and of what
// is chosen, brown the ink, pale blue a frame of film and so a pass, and red
// the frame where a failed run first differs. site/test/colours.test.ts holds
// the two to the same colours, and the text here to WCAG AA's contrast.
export const STYLE = `
:root {
  color-scheme: light dark;
  --ground: light-dark(#ffffff, #28100c);
  --ink: light-dark(#3b1712, #fff6e6);
  --quiet: light-dark(#6e4b43, #c3a798);
  --line: light-dark(#d5c3bc, #57302a);
  --bar: light-dark(#f6b01e, #3b1712);
  --side: light-dark(#f8f4f2, #3b1712);
  --hover: light-dark(#f1e9e6, #57302a);
  --chosen: light-dark(#fde6b3, #7d574c);
  --mark: light-dark(#8f1105, #f6b01e);
  --differs: light-dark(#8f1105, #ff9d8a);
  --film: light-dark(#3b1712, #57302a);
  --on-film: light-dark(#fff6e6, #fff6e6);
  --pass: light-dark(#bfe3ee, #bfe3ee);
  --on-pass: light-dark(#3b1712, #3b1712);
  --fail: light-dark(#d8321c, #d8321c);
  --on-fail: light-dark(#ffffff, #ffffff);
  --unsure: light-dark(#f6b01e, #f6b01e);
  --on-unsure: light-dark(#3b1712, #3b1712);
  font: 16px/1.5 "Schibsted Grotesk Variable", "Schibsted Grotesk", system-ui, sans-serif;
}
* { box-sizing: border-box; }
body { margin: 0; background: var(--ground); color: var(--ink); }
.app { min-height: 100vh; display: flex; flex-direction: column; }
header { padding: 0.75rem 1.5rem; background: var(--bar); }
h1, h2, h3, h4 { font-weight: 800; letter-spacing: -0.02em; line-height: 1.2; }
h1 { display: flex; align-items: center; gap: 0.5em; font-size: 1.35rem; margin: 0; }
/* The icon, site/src/assets/mark.svg, drawn here as the page may load no
   picture that is not recorded. A tenth of an em is one of its 16 units. */
h1::before {
  content: ""; flex: none; width: 1.6em; height: 1.6em; border-radius: 0.25em;
  background:
    linear-gradient(#d8321c, #d8321c) 1.1em 1em / 0.3em 0.3em no-repeat,
    linear-gradient(#bfe3ee, #bfe3ee) 0.6em 1.05em / 0.3em 0.25em no-repeat,
    radial-gradient(circle at 0.7em 0.65em, #f6b01e 0.25em, transparent 0.27em),
    linear-gradient(#3b1712, #3b1712) 0.7em 0.8em / 0.9em 0.7em no-repeat,
    radial-gradient(circle at 0.7em 0.7em, #3b1712 0.6em, transparent 0.62em),
    radial-gradient(circle at 0.7em 0.9em, #3b1712 0.6em, transparent 0.62em),
    #f6b01e;
}
.layout { flex: 1; display: grid; grid-template-columns: clamp(16rem, 27vw, 22rem) minmax(0, 1fr); }
main { padding: 1.5rem clamp(1rem, 2.5vw, 2rem) 4rem; }
main h2 { margin: 0 0 0.25rem; font-size: 1.75rem; overflow-wrap: anywhere; text-wrap: balance; }
main h3 { margin: 2rem 0 0.5rem; font-size: 1.2rem; overflow-wrap: anywhere; }
main h4 { margin: 1.25rem 0 0.4rem; font-size: 1rem; }
main p { margin: 0.35rem 0; max-width: 80ch; overflow-wrap: anywhere; }
button { font: inherit; color: inherit; cursor: pointer; }
main button { padding: 0.2rem 0.7rem; border: 1px solid var(--line); border-radius: 0.4rem; background: var(--ground); font-weight: 600; }
button:hover, main button:hover { background: var(--hover); }
main button[aria-current="true"] { background: var(--chosen); border-color: var(--mark); }
:focus-visible { outline: 3px solid var(--mark); outline-offset: 2px; }
.runs { padding: 1.5rem 1rem; background: var(--side); border-right: 1px solid var(--line); }
.runs h2 { margin: 0 0.5rem; font-size: 1.35rem; }
.runs h3 { margin: 1.5rem 0.5rem 0.35rem; font-size: 0.95rem; color: var(--quiet); letter-spacing: 0; }
.runs ul { list-style: none; padding: 0; margin: 0; }
.runs li { margin-bottom: 0.6rem; }
.runs button { display: block; width: 100%; padding: 0.35rem 0.5rem; border: 0; border-left: 4px solid transparent; border-radius: 0.3rem; background: none; text-align: left; font-weight: 600; line-height: 1.3; overflow-wrap: anywhere; }
.runs button:hover { background: var(--hover); }
.runs button[aria-current="true"] { background: var(--chosen); border-left-color: var(--mark); font-weight: 800; }
.runs .badge { margin-left: 0.75rem; }
.runs time { font-size: 0.85rem; color: var(--quiet); white-space: nowrap; }
.runs .earlier { margin: 0.5rem 0 0 0.75rem; padding-left: 0.5rem; border-left: 1px solid var(--line); font-size: 0.9rem; }
.badge, .outcome { display: inline-block; padding: 0.05rem 0.55rem; border: 1px solid transparent; border-radius: 1rem; font-size: 0.8rem; font-weight: 700; }
main .outcome { margin: 0.6rem 0; padding: 0.15rem 0.8rem; font-size: 0.95rem; }
.pass { background: var(--pass); color: var(--on-pass); }
.fail { background: var(--fail); color: var(--on-fail); }
.tool_error { background: var(--unsure); color: var(--on-unsure); }
.running { border-color: currentcolor; }
.divergence { margin: 1.75rem 0; padding: 1rem 1.25rem 1.25rem; border: 2px solid var(--line); border-radius: 0.6rem; }
.divergence h3 { margin-top: 0; }
/* Only a run that differs has the frames around where it does. */
.divergence:has(.frames) { border-color: var(--fail); }
.divergence:has(.frames) h3 { color: var(--differs); }
.divergence h3 + p { font-weight: 600; }
.divergence button { margin: 0.5rem 0; }
.causes { padding-left: 1.25rem; }
.causes li { margin: 0.4rem 0; }
.causes button { margin: 0; padding-block: 0; }
/* A strip of film, with the frame where the run differs marked. */
.frames { display: flex; flex-wrap: wrap; gap: 0.75rem; margin-top: 0.75rem; padding: 0.75rem; border-radius: 0.4rem; background: var(--film); color: var(--on-film); }
.frames:empty { display: none; }
.frames img.frame { flex: 0 1 22rem; min-width: 0; border: 0; }
.frames img.frame[alt^="This run after"] { outline: 4px solid var(--fail); }
.streams { margin: 1.5rem 0 1rem; padding: 0.5rem 1rem 0.75rem; border: 1px solid var(--line); border-radius: 0.6rem; }
.streams legend { padding: 0 0.4rem; font-weight: 700; }
.streams label { display: inline-block; margin-right: 1rem; }
input { accent-color: var(--mark); }
table { border-collapse: collapse; width: 100%; margin: 0.5rem 0; }
.events td:nth-child(-n+2), .events button { white-space: nowrap; }
section.network { overflow-x: auto; }
.events td:last-child { overflow-wrap: anywhere; }
th, td { text-align: left; padding: 0.35rem 0.6rem; border-bottom: 1px solid var(--line); vertical-align: top; }
th { font-size: 0.85rem; color: var(--quiet); }
tr.selected, .trace li.selected { background: var(--chosen); }
tr.failed, .refused, .nondeterminism { color: var(--differs); font-weight: 600; }
.lane-scroll { overflow-x: auto; }
.lanes h4 { margin: 0.5rem 0 0.15rem; position: sticky; left: 0; width: max-content; }
.lanes ol { display: grid; list-style: none; margin: 0; padding: 3px; width: max-content; }
.lanes li { padding: 0 1px; }
.lanes button { width: 100%; padding: 0.15rem 0; border: 1px solid var(--line); border-radius: 0.3rem; font-size: 0.8rem; }
.lanes button.traced { background: var(--pass); color: var(--on-pass); border-color: var(--on-pass); }
.lanes button[aria-current="true"] { background: var(--chosen); color: var(--ink); outline: 2px solid var(--mark); }
.lanes button.span { border-style: dashed; }
.lanes button.later { opacity: 0.75; }
.trace ol, .trace ul { list-style: none; padding-left: 1rem; }
/* An event in a lane has its stream as its class: tree, frame, network. */
ul.tree, .tree ul { list-style: none; padding-left: 1.1rem; }
ul.tree { margin: 0; padding: 0.75rem 1rem; border-radius: 0.4rem; background: var(--side); overflow-wrap: anywhere; }
.states { color: var(--quiet); }
img.frame { max-width: min(480px, 100%); border: 1px solid var(--line); border-radius: 0.3rem; }
ul.tree, .body { font: 0.85rem/1.6 "Spline Sans Mono", ui-monospace, monospace; }
.body { margin: 0; padding: 0.75rem 1rem; border-radius: 0.4rem; background: var(--side); overflow: auto; }
.error { margin: 0; padding: 0.75rem 1.5rem; background: var(--fail); color: var(--on-fail); font-weight: 600; }
/* Forced colours paint over the grounds and borders that say what is chosen. */
@media (forced-colors: active) {
  .runs button { border-left-color: Canvas; }
  button[aria-current="true"] { outline: 2px solid Highlight; }
  :focus-visible { outline: 3px solid Highlight; }
}
@media (max-width: 45rem) {
  .layout { grid-template-columns: minmax(0, 1fr); align-content: start; }
  header { padding-inline: 1rem; }
  .runs { border-right: 0; border-bottom: 1px solid var(--line); padding-inline: 0.5rem; }
  main { padding: 1.25rem 1rem 3rem; overflow-wrap: anywhere; }
  main h2 { font-size: 1.4rem; }
  th, td { padding: 0.25rem; overflow-wrap: break-word; }
  .events button { padding-inline: 0.4rem; }
  .network td:nth-child(3) { min-width: 12rem; }
}
`;
