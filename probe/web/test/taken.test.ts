import assert from "node:assert/strict";
import { test } from "node:test";
import { Answers, TAKEN_TASKS, UNASKED_MS } from "../src/taken.ts";

/** Answers on a page whose tasks run when told to. */
function page(isAtWork = () => false) {
  const tasks: Array<() => void> = [];
  const timers: Array<() => void> = [];
  const answers = new Answers(
    () => "http://shop.test/cart/",
    (then) => tasks.push(then),
    isAtWork,
    (then, ms) => {
      assert.equal(ms, UNASKED_MS);
      timers.push(then);
    },
  );
  /** What the gate has been told so far. */
  const told: unknown[] = [];
  const ask = (url: string, method = "GET") =>
    void answers.taken(method, url).then((said) => told.push(said));
  const run = async (count = Infinity) => {
    for (; count > 0 && tasks.length > 0; count--) tasks.shift()!();
    await new Promise(setImmediate);
  };
  /** Lets the time pass in which the gate asks. */
  const wait = () => timers.splice(0).forEach((then) => then());
  return { answers, told, ask, run, wait };
}

const ITEMS = "http://shop.test/cart/items";

test("an answer is taken once its body has been read and the page has acted on it", async () => {
  const { answers, told, ask, run } = page();
  const asked = answers.asks("get", "items#top");
  ask(ITEMS);
  await run();
  assert.deepEqual(told, []);
  asked.answered();
  const hasRead = asked.reads();
  await run();
  assert.deepEqual(told, []);
  hasRead();
  await run(0);
  assert.deepEqual(told, []);
  await run();
  assert.deepEqual(told, [true]);
});

test("an answer that the page does not read is taken all the same", async () => {
  const { answers, told, ask, run } = page();
  answers.asks("GET", "items").answered();
  await run();
  ask(ITEMS);
  await run();
  assert.deepEqual(told, [true]);
});

test("the tasks an answer sets off come first, but not for ever", async () => {
  let atWork = true;
  const { answers, told, ask, run } = page(() => atWork);
  answers.asks("GET", "items").answered();
  ask(ITEMS);
  await run(3);
  assert.deepEqual(told, []);
  atWork = false;
  await run(1);
  assert.deepEqual(told, [true]);

  atWork = true;
  answers.asks("GET", "items").answered();
  ask(ITEMS);
  await run(TAKEN_TASKS);
  assert.deepEqual(told, [true]);
  await run(1);
  assert.deepEqual(told, [true, true]);
});

test("requests that are alike are told apart by their order", async () => {
  const { answers, told, ask, run } = page();
  const [first, second, third] = [1, 2, 3].map(() => answers.asks("GET", "items"));
  first!.dropped();
  ask(ITEMS);
  await run();
  assert.deepEqual(told, [false]);
  ask(ITEMS);
  third!.answered();
  await run();
  assert.deepEqual(told, [false]);
  second!.answered();
  await run();
  assert.deepEqual(told, [false, true]);
  ask(ITEMS);
  await run();
  assert.deepEqual(told, [false, true, true]);
});

test("a page says so when it gives up on a request, and when it made none", async () => {
  const { answers, told, ask, run } = page();
  const asked = answers.asks("POST", "items");
  ask(ITEMS);
  ask(ITEMS, "POST");
  await run();
  assert.deepEqual(told, [null]);
  asked.dropped();
  await run();
  assert.deepEqual(told, [null, false]);
});

test("a request that the browser never told of is not taken for the next", async () => {
  const { answers, told, ask, run, wait } = page();
  answers.asks("GET", "items").dropped();
  answers.asks("GET", "items").answered();
  await run();
  wait();
  const next = answers.asks("GET", "items");
  ask(ITEMS);
  await run();
  wait();
  assert.deepEqual(told, []);
  next.answered();
  await run();
  assert.deepEqual(told, [true]);
});

test("a request that the page only may make is forgotten if the gate does not ask", async () => {
  const { answers, told, ask, run, wait } = page();
  answers.asks("GET", "a.js", true);
  wait();
  ask("http://shop.test/cart/a.js");
  await run();
  assert.deepEqual(told, [null]);
  // One it has asked about is waited for.
  const made = answers.asks("GET", "b.js", true);
  ask("http://shop.test/cart/b.js");
  wait();
  await run();
  assert.deepEqual(told, [null]);
  made.answered();
  await run();
  assert.deepEqual(told, [null, true]);
});

test("the gate holds the answers that it asks about", async () => {
  const { answers, ask } = page();
  const asked = answers.asks("GET", "items");
  assert.equal(asked.isHeld(), false);
  ask(ITEMS);
  assert.equal(asked.isHeld(), true);
});
