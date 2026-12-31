import assert from "node:assert/strict";
import { test } from "node:test";
import { trackFiles } from "../src/files.ts";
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
