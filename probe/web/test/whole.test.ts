import assert from "node:assert/strict";
import { test } from "node:test";
import { giveWhole, SILENCE_MS } from "../src/whole.ts";

const text = (part: unknown) => new TextDecoder().decode(part as Uint8Array);

/** A body that comes when told to, on a page whose timers run when told to. */
function body() {
  let from!: ReadableByteStreamController;
  let why: unknown;
  const stream = new ReadableStream({
    type: "bytes",
    start: (controller) => void (from = controller),
    cancel: (reason) => void (why = reason),
  });
  const timers = new Map<number, () => void>();
  let last = 0;
  giveWhole(
    stream,
    (then, ms) => {
      assert.equal(ms, SILENCE_MS);
      timers.set(++last, then);
      return last;
    },
    (id) => void timers.delete(id!),
  );
  const turn = () => new Promise(setImmediate);
  return {
    stream,
    send: async (part: string) => {
      from.enqueue(new TextEncoder().encode(part));
      await turn();
    },
    end: async () => {
      from.close();
      await turn();
    },
    fail: (e: Error) => from.error(e),
    silence: async () => {
      for (const [id, then] of timers) if (timers.delete(id)) then();
      await turn();
    },
    why: () => why,
  };
}

/** The parts that come of reading a stream to its end. */
async function parts(stream: ReadableStream): Promise<string[]> {
  const read = [];
  const reader = stream.getReader();
  for (let r; !(r = await reader.read()).done; ) read.push(typeof r.value === "string" ? r.value : text(r.value));
  return read;
}

const ways: Record<string, (stream: ReadableStream) => Promise<string[]>> = {
  "a reader": parts,
  "a loop": async (stream) => {
    const read = [];
    for await (const part of stream as unknown as AsyncIterable<Uint8Array>) read.push(text(part));
    return read;
  },
  "another stream": (stream) => parts(stream.pipeThrough(new TextDecoderStream() as never)),
  "a copy": async (stream) => parts(stream.tee()[1]),
  "what it is written to": async (stream) => {
    const read: string[] = [];
    await stream.pipeTo(new WritableStream({ write: (part) => void read.push(text(part)) }));
    return read;
  },
};

for (const [way, read] of Object.entries(ways)) {
  test(`${way} has a body that comes in parts as one`, async () => {
    const b = body();
    const all = read(b.stream);
    for (const part of ["one ", "two ", "three"]) await b.send(part);
    await b.end();
    assert.deepEqual(await all, ["one two three"]);
  });
}

test("what has come is given once no more does, and nothing is lost", async () => {
  const b = body();
  const all = parts(b.stream);
  await b.silence();
  await b.send("one ");
  await b.send("two ");
  await b.silence();
  await b.send("three ");
  await b.silence();
  await b.send("four");
  await b.end();
  assert.deepEqual(await all, ["one two ", "three ", "four"]);
});

test("an empty body has no parts", async () => {
  const b = body();
  const all = parts(b.stream);
  await b.end();
  assert.deepEqual(await all, []);
});

test("a body that fails says why", async () => {
  const b = body();
  const all = parts(b.stream);
  await b.send("one");
  const e = new Error("gone");
  b.fail(e);
  await assert.rejects(all, (said) => said === e);
});

test("a page that cancels a body cancels the browser's", async () => {
  const b = body();
  const reader = b.stream.getReader();
  const read = reader.read();
  await b.send("one");
  await reader.cancel("enough");
  assert.equal((await read).done, true);
  assert.equal(b.why(), "enough");
});

test("a reader into the page's own memory fills it", async () => {
  const b = body();
  const reader = b.stream.getReader({ mode: "byob" });
  const read = reader.read(new Uint8Array(5));
  await b.send("one ");
  await b.send("two");
  await b.end();
  assert.equal(text((await read).value), "one t");
  assert.equal(text((await reader.read(new Uint8Array(5))).value), "wo");
  assert.equal((await reader.read(new Uint8Array(5))).done, true);
});

test("a body is locked as long as its reader is, and other readers read on", async () => {
  const b = body();
  const { stream } = b;
  assert.equal(stream.locked, false);
  const reader = stream.getReader();
  assert.equal(stream.locked, true);
  assert.throws(() => stream.getReader(), TypeError);
  const read = reader.read();
  await b.send("one");
  await b.silence();
  assert.equal(text((await read).value), "one");
  reader.releaseLock();
  assert.equal(stream.locked, false);
  const rest = parts(stream);
  await b.send("two");
  await b.end();
  assert.deepEqual(await rest, ["two"]);
});

test("a response whose body was looked at can be read whole", async () => {
  const response = new Response("hello");
  giveWhole(response.body!, setTimeout as never, clearTimeout as never);
  assert.equal(response.body!.locked, false);
  assert.equal(await response.text(), "hello");
  assert.throws(() => response.body!.getReader(), TypeError);
});
