import assert from "node:assert/strict";
import { test } from "node:test";
import { CLOSED_MS, trackDialogs, trackFiles } from "../src/files.ts";
import { IdleTracker } from "../src/idle.ts";

/** A page whose reads end when the test says so. */
function page() {
  const ends: Array<() => void> = [];
  const reading = () => new Promise<void>((resolve) => ends.push(resolve));
  class FakeReader extends EventTarget {
    readAsText(_: unknown) {
      if (ends.length > 0) throw new Error("reading already");
      ends.push(() => this.dispatchEvent(new Event("loadend")));
    }
  }
  class FakeBlob {
    text() { return reading(); }
  }
  const win = { FileReader: FakeReader, Blob: FakeBlob, createImageBitmap: reading };
  const tracker = new IdleTracker(() => {}, () => 1, queueMicrotask);
  trackFiles(win as unknown as Window, tracker);
  const end = async () => {
    ends.splice(0).forEach((e) => e());
    await new Promise((resolve) => setImmediate(resolve));
  };
  return { win, tracker, end };
}

test("a page is busy while it reads a file, however it does", async () => {
  const { win, tracker, end } = page();
  for (const read of [
    () => new win.FileReader().readAsText("a"),
    () => new win.Blob().text(),
    () => win.createImageBitmap(),
  ]) {
    assert.ok(tracker.idle);
    void read();
    assert.ok(tracker.pending((reason) => reason === "read file"));
    await end();
    assert.ok(tracker.idle);
  }
});

test("a reader that refuses to read leaves nothing pending", async () => {
  const { win, tracker, end } = page();
  const reader = new win.FileReader();
  reader.readAsText("a");
  assert.throws(() => reader.readAsText("b"), /reading already/);
  await end();
  assert.ok(tracker.idle);
});

/** A page with file inputs, whose browser opens a dialog for a click on one. */
function dialogs() {
  class FakeElement extends EventTarget {
    isConnected = true;
    localName = "input";
    type = "file";
    click() {
      const click = new Event("click", { cancelable: true });
      Object.defineProperty(click, "composedPath", { value: () => [this] });
      if (this.isConnected) win.dispatchEvent(click);
    }
  }
  class FakeInput extends FakeElement {
    showPicker() {}
  }
  const win = Object.assign(new EventTarget(), {
    HTMLElement: FakeElement,
    HTMLInputElement: FakeInput,
    navigator: { userActivation: { isActive: true } },
  });
  const timers: Array<{ then: () => void; ms: number }> = [];
  const tracker = new IdleTracker(() => {}, () => 1, queueMicrotask);
  trackDialogs(win as unknown as Window, tracker, (then, ms) => timers.push({ then, ms }));
  const pass = (ms: number) => timers.filter((t) => t.ms <= ms).forEach((t) => t.then());
  return { win, tracker, pass, input: new FakeInput() };
}

test("a page that opens the dialog for files is busy until it hears that it is closed", () => {
  for (const [connected, open] of [[true, "click"], [false, "click"], [true, "showPicker"]] as const) {
    const { tracker, pass, input } = dialogs();
    input.isConnected = connected;
    input[open]();
    pass(0);
    assert.ok(tracker.pending((reason) => reason === "pick file"), `${open} ${connected}`);
    input.dispatchEvent(new Event("cancel"));
    assert.ok(tracker.idle);
  }
});

test("a dialog that never says that it is closed is let go", () => {
  const { tracker, pass, input } = dialogs();
  input.click();
  pass(CLOSED_MS - 1);
  assert.ok(!tracker.idle);
  pass(CLOSED_MS);
  assert.ok(tracker.idle);
});

test("a click that opens no dialog keeps nothing busy", () => {
  const { win, tracker, pass, input } = dialogs();
  win.addEventListener("click", (e) => e.preventDefault());
  input.click();
  pass(0);
  assert.ok(tracker.idle);
  input.type = "text";
  input.click();
  assert.ok(tracker.idle);
  // The browser opens none that no person asked for.
  input.type = "file";
  win.navigator.userActivation.isActive = false;
  input.isConnected = false;
  input.click();
  assert.ok(tracker.idle);
});
