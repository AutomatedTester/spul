// The live view, described by meaning. Every locator here is a role and an
// accessible name, so the suite reads like what a person sees.
import type { Element, Session } from "../../client/ts/src/index.ts";

export type Outcome = "pass" | "fail" | "tool_error" | "running";
export type Stream = "action" | "tree" | "network" | "log" | "clock" | "frame" | "service" | "span";

export class LiveView {
  readonly session: Session;
  constructor(session: Session) {
    this.session = session;
  }

  title(): Element { return this.session.app.heading("Spul live view"); }
  runs(): Element { return this.session.app.navigation("Runs"); }
  /** A run that names no test, by its id. */
  run(id: string): Element { return this.runs().button(id); }
  /** A test, which stands for its newest run, under its outcome: "Failed" or "Passed". */
  test(name: string, under: string): Element { return this.runs().list(under).button(name); }
  /** One of the test's runs before its newest. */
  earlierRun(test: string, id: string): Element { return this.runs().list(`Earlier runs of ${test}`).button(id); }
  testHeading(name: string): Element { return this.session.app.heading(name); }
  /** Which run of its test is open. */
  runNote(id: string): Element { return this.session.app.role("note", `Run ${id}`); }
  runHeading(id: string): Element { return this.session.app.heading(`Run ${id}`); }
  outcome(outcome: Outcome): Element { return this.session.app.status(`Outcome: ${outcome}`); }

  stream(stream: Stream): Element { return this.session.app.role("group", "Streams").checkbox(stream); }

  events(): Element { return this.session.app.table("Events"); }
  event(seq: number): Element { return this.events().button(`Event ${seq}`); }

  /** An event's one-line summary in the event list. */
  eventSummary(text: string): Element { return this.events().role("cell", text); }
  /** A line about the run's starting state: its snapshot, or an empty browser. */
  startingState(text: string): Element { return this.session.app.role("note", text); }

  /** The detail of the selected event. */
  detail(seq: number): Element { return this.session.app.region(`Event ${seq}`); }
  tree(seq: number): Element { return this.detail(seq).list("Semantic tree"); }
  /** A node of the semantic tree at an event, as `role "name"` (and `= "value"`). */
  node(seq: number, role: string, name: string, value?: string): Element {
    const label = `${role} ${JSON.stringify(name)}${value === undefined ? "" : ` = ${JSON.stringify(value)}`}`;
    return this.tree(seq).role("listitem", label);
  }
  frame(seq: number, recordedAt: number): Element { return this.detail(seq).img(`Frame from event ${recordedAt}`); }

  /** The first divergence of the open run from its baseline. */
  divergence(baseline: string): Element { return this.session.app.region(`First divergence from ${baseline}`); }
  divergenceNote(baseline: string, text: string): Element { return this.divergence(baseline).role("note", text); }
  showDivergentEvent(baseline: string, seq: number): Element { return this.divergence(baseline).button(`Show event ${seq}`); }
  divergenceFrame(baseline: string, name: string): Element { return this.divergence(baseline).img(name); }

  /** One process's lane: `browser`, `spul` or `service:<name>`. */
  lane(process: string): Element { return this.session.app.region("Processes").list(`Lane of ${process}`); }
  /** An event in its process's lane, by its number and what it was. */
  laneEvent(process: string, seq: number, text: string): Element { return this.lane(process).button(`${seq}: ${text}`); }
  /** What a process had last done by the chosen event. */
  laneNote(text: string): Element { return this.session.app.region("Processes").role("note", text); }

  /** The trace of the chosen event: everything its action led to. */
  trace(seq: number): Element { return this.session.app.region(`Trace of event ${seq}`); }
  /** A step of that trace; `under` is the step it hangs from. */
  traceStep(seq: number, text: string, under?: string): Element {
    const steps = this.trace(seq).list("Trace");
    return (under === undefined ? steps : steps.role("listitem", under)).role("listitem", text);
  }

  /** A cause behind the first divergence, in the words of its report. */
  cause(baseline: string, text: string): Element { return this.divergence(baseline).list("Because").role("listitem", text); }

  network(): Element { return this.session.app.table("Network log"); }
  networkHeading(seq: number): Element { return this.session.app.heading(`Network at event ${seq}`); }
  /** One request in the network log; `answeredBy` is "the network" outside a gated world. */
  exchange(seq: number, method: string, url: string, status: number, ms: number, answeredBy = "the network"): Element {
    return this.network().row(`Event ${seq} ${method} ${url} ${status} ${ms} ms, answered by ${answeredBy}`);
  }
  /** A request still waiting for its answer at the chosen event. */
  pending(seq: number, method: string, url: string, poll = false): Element {
    return this.network().row(`Event ${seq} ${method} ${url} pending${poll ? ", a poll" : ""}`);
  }
  refusedRow(seq: number, method: string, url: string): Element { return this.network().row(`Event ${seq} ${method} ${url} refused`); }
  refused(seq: number, method: string, url: string): Element {
    return this.session.app.alert(`Refused at event ${seq}: ${method} ${url}: no fixture, tape or pass-through answers it`);
  }

  clock(): Element { return this.session.app.region("Clock"); }
  /** A line of the clock panel, such as "Virtual clock from ..., seed 42". */
  clockNote(text: string): Element { return this.clock().role("note", text); }
  escaped(seq: number, api: string, detail?: string): Element {
    return this.clock().list("Escaped the clock").role("listitem", `Event ${seq}: ${api}${detail === undefined ? "" : `, ${detail}`}`);
  }
}
