// The browser entry point: loads runs from the timelines directory next to
// the page and keeps the view, the state and the location hash in step.
import { mount } from "./dom.ts";
import { HttpSource } from "./source.ts";
import { REMEMBERED_RUN, compared, formatHash, initial, loaded, parseHash, render, startingRun, update, type State } from "./view.ts";
import type { Msg } from "./vnode.ts";

const root = document.getElementById("app")!;
const source = new HttpSource(new URL("timelines/", document.baseURI).href);
let state: State = initial();
/** Counts run loads, so only the latest one is shown. */
let loads = 0;

function show(next: State): void {
  try {
    mount(root, render(next, (hash) => source.blobUrl(hash)), dispatch);
    state = next;
  } catch (e) {
    // A malformed timeline must not freeze the view: say what went wrong.
    state = { ...state, error: `Could not show this: ${(e as Error).message}` };
    mount(root, render(state, (hash) => source.blobUrl(hash)), dispatch);
  }
  const hash = formatHash(state);
  if (hash !== location.hash && !(hash === "" && location.hash === "")) history.replaceState(null, "", hash || location.pathname);
}

async function openRun(id: string, seq?: number): Promise<void> {
  const load = ++loads;
  let run = state.runs.find((r) => r.id === id);
  if (!run) {
    // The run may be newer than the list: a link to it opens in this page
    // when only the hash changes.
    try {
      const runs = await source.runs();
      if (load !== loads) return;
      state = { ...state, runs };
      run = runs.find((r) => r.id === id);
    } catch (e) {
      if (load === loads) show({ ...state, error: `Could not load runs: ${(e as Error).message}` });
      return;
    }
  }
  if (!run) return show({ ...state, error: `No run named ${id}` });
  try {
    // A divergence that cannot be read, or takes long to work out, must not
    // hide the run itself.
    const divergence = source.divergence(id).catch((e: unknown) => ({ error: (e as Error).message }));
    const events = await source.events(id);
    if (load !== loads) return; // a later choice has superseded this one
    // Read state after the await, so changes made while loading are kept.
    // loaded() starts a fresh state for the run, clearing any earlier error.
    let next = loaded(state, run, events);
    if (seq !== undefined) next = update(next, { type: "event", seq });
    show(next);
    // Only a run the view could show is worth reopening.
    if (state.current?.run.id === id) remember(id);
    else forget(id);
    // Not waited for: a link or a click meanwhile goes first. It joins this
    // opening of the run, if that is still on screen.
    const opened = state.current;
    void divergence.then((found) => {
      if (found && state.current === opened) show(compared(state, id, found));
    });
  } catch (e) {
    if (load !== loads) return;
    forget(id);
    show({ ...state, error: `Could not load run ${id}: ${(e as Error).message}` });
  }
}

/** Storage may be unavailable (a sandboxed page, storage turned off): the
 * view then simply does not remember. */
function remembered(): string | null {
  try {
    return localStorage.getItem(REMEMBERED_RUN);
  } catch {
    return null;
  }
}

function remember(id: string): void {
  try {
    localStorage.setItem(REMEMBERED_RUN, id);
  } catch {
    // Not remembered; nothing else changes.
  }
}

/** Stops reopening `id`, a run that could not be loaded or shown. */
function forget(id: string): void {
  try {
    if (localStorage.getItem(REMEMBERED_RUN) === id) localStorage.removeItem(REMEMBERED_RUN);
  } catch {
    // Nothing was remembered.
  }
}

function dispatch(msg: Msg): void {
  if (msg.type === "run") void openRun(msg.id);
  else show(update(state, msg));
}

async function start(): Promise<void> {
  // Read the deep link before the first render rewrites the hash.
  const link = parseHash(location.hash);
  show(state);
  try {
    show({ ...state, runs: await source.runs() });
  } catch (e) {
    return show({ ...state, error: `Could not load runs: ${(e as Error).message}` });
  }
  // With no deep link, reopen the run chosen last.
  const { run, event } = startingRun(link, remembered(), state.runs);
  addEventListener("hashchange", () => {
    if (location.hash === formatHash(state)) return;
    const wanted = parseHash(location.hash);
    if (wanted.run) void openRun(wanted.run, wanted.event);
  });
  if (run) await openRun(run, event);
}

void start();
