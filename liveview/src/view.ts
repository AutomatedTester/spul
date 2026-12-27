// The live view as a pure function of its state. Every control has a role
// and an accessible name, because Spul tests this view by meaning.
import {
  STREAMS,
  clockAt,
  startingSnapshot,
  describeAnswer,
  exchangesAt,
  formatTime,
  frameAt,
  lanesOf,
  processOf,
  summary,
  traceAt,
  treeAt,
  type DivergeResult,
  type Exchange,
  type FrameRef,
  type Run,
  type SemanticNode,
  type TimelineEvent,
  type TraceStep,
} from "./model.ts";
import { h, type ChildArg, type Msg, type Stream, type VNode } from "./vnode.ts";
import { OutcomeBadge } from "./badge.ts";

export const TITLE = "Spul live view";

export interface State {
  runs: Run[];
  error?: string;
  current?: { run: Run; events: TimelineEvent[]; divergence?: Divergence };
  /** The selected event of the current run. */
  seq?: number;
  /** Streams the event list hides. */
  hidden: Stream[];
}

/** A run's first divergence, or why it could not be read. */
export type Divergence = DivergeResult | { error: string };

export function initial(): State {
  return { runs: [], hidden: [] };
}

/** The current run has loaded: show it, with its last event selected.
 * `divergence` is its first divergence from its baseline, when recorded. */
export function loaded(state: State, run: Run, events: TimelineEvent[], divergence?: Divergence): State {
  const next: State = { runs: state.runs, current: divergence ? { run, events, divergence } : { run, events }, hidden: state.hidden };
  const last = events.at(-1);
  if (last) next.seq = last.seq;
  return next;
}

export function update(state: State, msg: Msg): State {
  switch (msg.type) {
    case "event":
      if (!state.current?.events.some((e) => e.seq === msg.seq)) return state;
      return { ...state, seq: msg.seq };
    case "stream": {
      const hidden = state.hidden.includes(msg.stream)
        ? state.hidden.filter((s) => s !== msg.stream)
        : [...state.hidden, msg.stream];
      return { ...state, hidden };
    }
    case "run":
      // Loading a run is asynchronous; the app calls loaded() when it arrives.
      return state;
  }
}

export interface Selection {
  run?: string;
  event?: number;
}

/** Deep links: #run=<id>&event=<seq>. */
export function parseHash(hash: string): Selection {
  const params = new URLSearchParams(hash.replace(/^#/, ""));
  const out: Selection = {};
  const run = params.get("run");
  if (run) out.run = run;
  const event = params.get("event");
  if (run && event !== null && /^\d+$/.test(event)) out.event = Number(event);
  return out;
}

/** The localStorage key the view keeps the run chosen last under, so it
 * reopens there. A snapshot of the browser keeps it too. */
export const REMEMBERED_RUN = "spul.view.selected";

/** The run to open first: the deep link's, else the one chosen last
 * (`remembered`) if it is still among `runs`, else none. */
export function startingRun(link: Selection, remembered: string | null, runs: readonly Run[]): Selection {
  if (link.run) return link;
  if (remembered !== null && runs.some((r) => r.id === remembered)) return { run: remembered };
  return {};
}

export function formatHash(state: State): string {
  if (!state.current) return "";
  const params = new URLSearchParams({ run: state.current.run.id });
  if (state.seq !== undefined) params.set("event", String(state.seq));
  return `#${params.toString()}`;
}

/** Marks the chosen run or event. aria-current, not aria-pressed: these are
 * choices, not toggles. */
const current = (on: boolean): string | undefined => (on ? "true" : undefined);

/** An id-safe form of any string. */
const idPart = (s: string): string => s.replace(/[^\w-]/g, (c) => `_${c.codePointAt(0)!.toString(16)}`);

/** A short message, named so it can be found by role and name. */
const note = (text: string): VNode => h("p", { role: "note", "aria-label": text }, text);

function runList(state: State): VNode {
  return h(
    "nav",
    { "aria-label": "Runs", class: "runs" },
    h("h2", {}, "Runs"),
    h(
      "ul",
      {},
      state.runs.map((run) =>
        h(
          "li",
          {},
          h(
            "button",
            {
              type: "button",
              "data-key": `run:${run.id}`,
              "aria-current": current(state.current?.run.id === run.id),
              "aria-describedby": `run-outcome-${idPart(run.id)}`,
              onClick: { type: "run", id: run.id },
            },
            run.id,
          ),
          " ",
          h("span", { id: `run-outcome-${idPart(run.id)}`, class: `badge ${run.outcome}` }, run.outcome),
        ),
      ),
    ),
  );
}

const OUTCOME_NOTES: Partial<Record<Run["outcome"], string>> = {
  tool_error: "Spul itself failed during this run: this is neither a pass nor a fail.",
  running: "This run has not finished.",
};

/** What the run's browser held when the app opened. */
function startingState(run: Run, events: TimelineEvent[]): ChildArg[] {
  const snapshot = startingSnapshot(events);
  // A run still going may restore a snapshot before its first action.
  const opened = events.some((e) => e.stream === "action" && e.body["source"] !== "spul");
  return [
    h("h3", {}, "Starting state"),
    snapshot
      ? [
          note(`Snapshot ${snapshot.name}, restored at event ${snapshot.seq} before the app opened`),
          note(`Snapshot id ${snapshot.id}, ${snapshot.bytes} bytes of browser state`),
        ]
      : run.outcome === "running" && !opened
        ? note("Not known yet: the app has not opened.")
        : note("An empty browser: this run did not start from a snapshot."),
  ];
}

function runHeader(run: Run, events: TimelineEvent[]): ChildArg[] {
  const note_ = OUTCOME_NOTES[run.outcome];
  return [
    h("h2", {}, `Run ${run.id}`),
    OutcomeBadge({ outcome: run.outcome }),
    note_ ? note(note_) : null,
    h("p", {}, `Started ${run.started_at}`),
    h("h3", { id: "nondeterminism-heading" }, "Declared nondeterminism"),
    run.nondeterminism.length === 0
      ? note("None: this run was fully controlled.")
      : h("ul", { "aria-labelledby": "nondeterminism-heading" }, run.nondeterminism.map((n) => h("li", { "aria-label": n }, n))),
    ...startingState(run, events),
  ];
}

function streamFilter(state: State): VNode {
  return h(
    "fieldset",
    { class: "streams" },
    h("legend", {}, "Streams"),
    STREAMS.map((stream) =>
      h(
        "label",
        {},
        h("input", {
          type: "checkbox",
          "data-key": `stream:${stream}`,
          checked: !state.hidden.includes(stream),
          onClick: { type: "stream", stream },
        }),
        ` ${stream}`,
      ),
    ),
  );
}

function eventTable(state: State, events: TimelineEvent[]): VNode {
  const shown = events.filter((e) => !state.hidden.includes(e.stream));
  return h(
    "table",
    { "aria-label": "Events", class: "events" },
    h("thead", {}, h("tr", {}, h("th", {}, "Event"), h("th", {}, "Time"), h("th", {}, "Stream"), h("th", {}, "Summary"))),
    h(
      "tbody",
      {},
      shown.map((event) =>
        h(
          "tr",
          { class: event.seq === state.seq ? "selected" : undefined },
          h(
            "td",
            {},
            h(
              "button",
              { type: "button", "data-key": `event:${event.seq}`, "aria-current": current(event.seq === state.seq), onClick: { type: "event", seq: event.seq } },
              `Event ${event.seq}`,
            ),
          ),
          h("td", {}, formatTime(event.t)),
          h("td", {}, event.stream),
          h("td", {}, summary(event)),
        ),
      ),
    ),
  );
}

/** A node's identity, which is also its list item's accessible name: role,
 * name and value. States are a description, so locators stay short. */
function describeNode(node: SemanticNode): string {
  const value = node.value === undefined || node.value === "" ? "" : ` = ${JSON.stringify(node.value)}`;
  return `${node.role} ${JSON.stringify(node.name)}${value}`;
}

function treeItem(node: SemanticNode): VNode {
  const label = describeNode(node);
  const statesId = `node-states-${idPart(node.id)}`;
  return h(
    "li",
    { "aria-label": label, "aria-describedby": node.states.length > 0 ? statesId : undefined },
    h("span", { class: "node" }, label),
    node.states.length > 0 ? [" ", h("span", { id: statesId, class: "states" }, `(${node.states.join(", ")})`)] : null,
    node.children.length > 0 ? h("ul", {}, node.children.map(treeItem)) : null,
  );
}

function eventDetail(events: TimelineEvent[], seq: number, blobUrl: (hash: string) => string): VNode | null {
  const event = events.find((e) => e.seq === seq);
  if (!event) return null;
  const tree = treeAt(events, seq);
  const frame = frameAt(events, seq);
  const blob = frame?.body["blob"];
  return h(
    "section",
    { "aria-labelledby": "event-heading", class: "detail" },
    h("h3", { id: "event-heading" }, `Event ${seq}`),
    h("p", {}, `${event.stream} at ${formatTime(event.t)}${event.cause ? `, caused by ${event.cause}` : ""}: ${summary(event)}`),
    h("h4", {}, tree ? `Semantic tree (version ${tree.version})` : "Semantic tree"),
    tree ? h("ul", { "aria-label": "Semantic tree", class: "tree" }, treeItem(tree.root)) : note("No tree recorded yet."),
    h("h4", {}, "Frame"),
    frame && typeof blob === "string"
      ? h("img", { src: blobUrl(blob), alt: `Frame from event ${frame.seq}`, class: "frame" })
      : note("No frame recorded yet."),
    h("h4", {}, "Body"),
    h("pre", { class: "body" }, JSON.stringify(event.body, null, 2)),
  );
}

/** What answered an exchange, in words. */
function answerer(x: Exchange): string {
  if (x.byFault) return "a fault";
  return x.answeredBy ? describeAnswer(x.answeredBy) : "the network";
}

/** An exchange's cells: event, method, URL, status, duration, answered by. */
function exchangeCells(x: Exchange): string[] {
  const head = [`Event ${x.seq}`, x.method, x.sentBy ? `${x.url} (from ${x.sentBy})` : x.url];
  const poll = x.periodic ? " (poll)" : "";
  switch (x.phase) {
    case "request":
      return [...head, "pending", "", poll.trim()];
    case "refused":
      return [...head, "refused", "", "nothing declared"];
    case "error":
      return [...head, "failed", x.duration_ms === undefined ? "" : `${x.duration_ms} ms`, `${x.error ?? "error"}${poll}`];
    case "response":
      return [...head, String(x.status), `${x.duration_ms ?? 0} ms`, `${answerer(x)}${poll}`];
  }
}

/** A row's accessible name. Chromium does not name rows from their cells,
 * so each row says what it is in a sentence. */
function exchangeLabel(x: Exchange): string {
  const head = `Event ${x.seq} ${x.method} ${x.url}${x.sentBy ? ` from ${x.sentBy}` : ""}`;
  const poll = x.periodic ? ", a poll" : "";
  switch (x.phase) {
    case "request":
      return `${head} pending${poll}`;
    case "refused":
      return `${head} refused`;
    case "error":
      return `${head} failed: ${x.error ?? "error"}${poll}`;
    case "response":
      return `${head} ${x.status} ${x.duration_ms ?? 0} ms, answered by ${answerer(x)}${poll}`;
  }
}

const failed = (x: Exchange): boolean => x.phase === "refused" || x.phase === "error" || (x.status ?? 0) >= 400;

/** The network as it stood at the selected event: one row per request. */
function networkLog(events: TimelineEvent[], seq: number): VNode {
  const exchanges = exchangesAt(events, seq);
  return h(
    "section",
    { "aria-labelledby": "network-heading", class: "network" },
    h("h3", { id: "network-heading" }, `Network at event ${seq}`),
    exchanges
      .filter((x) => x.phase === "refused")
      .map((x) => {
        const text = `Refused at event ${x.seq}: ${x.method} ${x.url}: no fixture, tape or pass-through answers it`;
        return h("p", { role: "alert", "aria-label": text, class: "refused" }, text);
      }),
    exchanges.length === 0
      ? note(`No network exchanges by event ${seq}.`)
      : h(
          "table",
          { "aria-label": "Network log" },
          h(
            "thead",
            {},
            h(
              "tr",
              {},
              ["Event", "Method", "URL", "Status", "Duration", "Answered by"].map((th) => h("th", {}, th)),
            ),
          ),
          h(
            "tbody",
            {},
            exchanges.map((x) =>
              h(
                "tr",
                { "data-key": `request:${x.request}`, class: failed(x) ? "failed" : undefined, "aria-label": exchangeLabel(x) },
                exchangeCells(x).map((cell) => h("td", {}, cell)),
              ),
            ),
          ),
        ),
  );
}

/** The first divergence from the baseline, read first: the one line CI
 * prints, the differing event of each run and the frames around it. */
function divergenceView(divergence: Divergence, blobUrl: (hash: string) => string): VNode {
  if ("error" in divergence) {
    return h(
      "section",
      { "aria-labelledby": "divergence-heading", class: "divergence" },
      h("h3", { id: "divergence-heading" }, "First divergence"),
      note(`The divergence could not be read: ${divergence.error}`),
    );
  }
  const result = divergence;
  const heading = `First divergence from ${result.baseline}`;
  const first = result.first;
  let body: ChildArg[];
  if (result.outcome === "same" || !first) {
    body = [note(`None: all ${result.aligned} events match the baseline.`)];
  } else {
    const frame = (ref: FrameRef | undefined, name: string): VNode | null =>
      ref ? h("img", { src: blobUrl(ref.blob), alt: `${name}, event ${ref.seq}`, class: "frame" }) : null;
    body = [
      note(first.line),
      first.event
        ? note(`This run, event ${first.event.seq}: ${summary(first.event)}`)
        : note("This run has no event here."),
      first.counterpart
        ? note(`Baseline ${result.baseline}, event ${first.counterpart.seq}: ${summary(first.counterpart)}`)
        : note(`Baseline ${result.baseline} has no event here.`),
      first.causes && first.causes.length > 0
        ? h(
            "ol",
            { "aria-label": "Because", class: "causes" },
            first.causes.map((cause) => {
              const seq = cause.seq;
              return h(
                "li",
                { "aria-label": cause.line },
                `because ${cause.line} `,
                seq === undefined ? null : h("button", { type: "button", "data-key": `cause:${seq}`, onClick: { type: "event", seq } }, `Show event ${seq}`),
              );
            }),
          )
        : null,
      note(`${result.aligned} events matched before it.`),
      first.event
        ? h(
            "button",
            { type: "button", "data-key": `diverge:${first.event.seq}`, onClick: { type: "event", seq: first.event.seq } },
            `Show event ${first.event.seq}`,
          )
        : null,
      h(
        "div",
        { class: "frames" },
        frame(first.frames.before, "This run before"),
        frame(first.frames.after, "This run after"),
        frame(first.frames.baseline_before, "Baseline before"),
        frame(first.frames.baseline_after, "Baseline after"),
      ),
    ];
    if (result.same_inputs) {
      const escaped = result.nondeterminism?.escaped;
      const text = `Undeclared nondeterminism: the same inputs as ${result.baseline} gave a different result.${escaped ? ` Escaped: ${escaped}` : ""}`;
      body.unshift(h("p", { role: "alert", "aria-label": text, class: "nondeterminism" }, text));
    }
  }
  return h("section", { "aria-labelledby": "divergence-heading", class: "divergence" }, h("h3", { id: "divergence-heading" }, heading), body);
}

/** One lane per process over the same columns, so events line up in the
 * order they happened. Choosing an event in any lane moves them all to it. */
function lanesPanel(events: TimelineEvent[], seq: number): VNode | null {
  const lanes = lanesOf(events);
  if (lanes.length === 0) return null;
  const column = new Map(events.map((e, i) => [e.seq, i + 1]));
  const trace = events.find((e) => e.seq === seq)?.origin?.trace_id;
  return h(
    "section",
    { "aria-labelledby": "processes-heading", class: "lanes" },
    h("h3", { id: "processes-heading" }, "Processes"),
    h(
      "div",
      { class: "lane-scroll" },
      lanes.map((lane) => [
        h("h4", {}, lane.process),
        h(
          "ol",
          { "aria-label": `Lane of ${lane.process}`, style: `grid-template-columns: repeat(${events.length}, 2.2rem)` },
          lane.events.map((event) => {
            const traced = trace !== undefined && event.origin?.trace_id === trace;
            const when = event.seq > seq ? " later" : "";
            return h(
              "li",
              { style: `grid-column: ${column.get(event.seq)}` },
              h(
                "button",
                {
                  type: "button",
                  "data-key": `lane:${event.seq}`,
                  class: `${event.stream}${traced ? " traced" : ""}${when}`,
                  title: summary(event),
                  "aria-label": `${event.seq}: ${summary(event)}`,
                  "aria-current": current(event.seq === seq),
                  onClick: { type: "event", seq: event.seq },
                },
                String(event.seq),
              ),
            );
          }),
        ),
      ]),
    ),
    lanes.map((lane) => {
      const last = lane.events.findLast((e) => e.seq <= seq);
      return note(last ? `${lane.process}, by event ${seq}: ${summary(last)} (event ${last.seq})` : `${lane.process} had done nothing by event ${seq}`);
    }),
  );
}

/** What the selected event's action led to, across processes, with each
 * span a service exported under the call that caused it. */
function tracePanel(events: TimelineEvent[], seq: number): VNode | null {
  if (lanesOf(events).length === 0) return null;
  const steps = traceAt(events, seq);
  const item = (step: TraceStep): VNode => {
    // The seq tells apart two events that did the same thing.
    const label = `${step.event.seq}: ${processOf(step.event)}: ${summary(step.event)}`;
    const chosen = step.event.seq === seq;
    return h(
      "li",
      { "aria-label": label, class: chosen ? "selected" : undefined, "aria-current": chosen ? "true" : undefined },
      label,
      step.under.length > 0 ? h("ul", {}, step.under.map(item)) : null,
    );
  };
  return h(
    "section",
    { "aria-labelledby": "trace-heading", class: "trace" },
    h("h3", { id: "trace-heading" }, `Trace of event ${seq}`),
    steps ? h("ol", { "aria-label": "Trace" }, steps.map(item)) : note(`Event ${seq} has no trace.`),
  );
}

/** The run clock at the selected event. */
function clockPanel(events: TimelineEvent[], seq: number): VNode {
  const clock = clockAt(events, seq);
  let body: ChildArg[];
  if (!clock) {
    body = [note(`No clock recorded by event ${seq}.`)];
  } else if (clock.mode === "real") {
    body = [note(`Wall clock from ${clock.start}: this run's time was not controlled.`)];
  } else {
    body = [
      note(`Virtual clock from ${clock.start}${clock.seed === undefined ? "" : `, seed ${clock.seed}`}`),
      note(`At event ${seq}: ${clock.wall}, ${(clock.position ?? 0) / 1_000_000} ms after the start`),
    ];
  }
  if (clock) {
    body.push(
      clock.escaped.length === 0
        ? note(`Nothing has escaped the clock by event ${seq}.`)
        : h(
            "ul",
            { "aria-label": "Escaped the clock", class: "escaped" },
            clock.escaped.map((e) => {
              const text = `Event ${e.seq}: ${e.api}${e.detail === undefined ? "" : `, ${e.detail}`}`;
              return h("li", { "aria-label": text }, text);
            }),
          ),
    );
  }
  return h("section", { "aria-labelledby": "clock-heading", class: "clock" }, h("h3", { id: "clock-heading" }, "Clock"), body);
}

export function render(state: State, blobUrl: (hash: string) => string): VNode {
  const current = state.current;
  return h(
    "div",
    { class: "app" },
    h("header", {}, h("h1", {}, TITLE)),
    state.error ? h("p", { role: "alert", "aria-label": state.error, class: "error" }, state.error) : null,
    h(
      "div",
      { class: "layout" },
      runList(state),
      h(
        "main",
        {},
        current
          ? [
              ...runHeader(current.run, current.events),
              current.divergence ? divergenceView(current.divergence, blobUrl) : null,
              state.seq === undefined ? null : lanesPanel(current.events, state.seq),
              streamFilter(state),
              eventTable(state, current.events),
              ...(state.seq === undefined
                ? [note("This run has no events yet.")]
                : [eventDetail(current.events, state.seq, blobUrl), tracePanel(current.events, state.seq), clockPanel(current.events, state.seq), networkLog(current.events, state.seq)]),
            ]
          : note("Choose a run to see its timeline."),
      ),
    ),
  );
}
