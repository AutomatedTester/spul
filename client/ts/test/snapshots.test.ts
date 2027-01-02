// A test whose world names a snapshot gets a session that started from it
// (spec/world.md): the client calls the project's setup and check functions
// in the sessions that Spul gives for them, and says how they went.
import { test } from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { runPromoted, Session, SpulFailure, SpulToolError, startReady, type Caller, type Method, type Methods, type SessionSnapshot } from "../src/index.ts";

const ROOT = import.meta.dirname;
const FILE = "snapshots/functions.ts";
const hash = (digit: string) => `sha256:${digit.repeat(64)}`;

/** A daemon whose sessions are for `work`, one after another. */
class Fake implements Caller {
  readonly calls: string[] = [];
  #sessions = 0;
  readonly work: Partial<SessionSnapshot>[];
  constructor(...work: Partial<SessionSnapshot>[]) {
    this.work = work;
  }
  call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    let result: unknown = {};
    if (method === "session.new") {
      const snapshot = { id: hash("a"), name: "signed-in", setup: FILE, inputs: hash("b"), restored: true, ...this.work[this.#sessions] };
      result = { session: `s${++this.#sessions}`, run: "r", snapshot };
      this.calls.push(method);
    } else {
      const { session, url, failed } = params as { session: string; url?: string; failed?: string };
      this.calls.push([session, method, url ?? failed].filter((part) => part !== undefined).join(" "));
    }
    return Promise.resolve(result as Methods[M]["result"]);
  }
  start = (): Promise<Session> => Session.start(this);
}

const BUILD = { restored: false };
const check = (name: string) => ({ check: `${FILE}#${name}` });

test("a session that started from the snapshot is the test's", async () => {
  const fake = new Fake({});
  assert.equal((await startReady(fake.start, { root: ROOT })).id, "s1");
  assert.deepEqual(fake.calls, ["session.new"]);
});

test("a snapshot that is missing is built, then checked, each in its own session", async () => {
  const fake = new Fake(BUILD, check("signedIn"), {});
  const session = await startReady(fake.start, { root: ROOT });
  assert.equal(session.id, "s3");
  assert.deepEqual(fake.calls, [
    "session.new", "s1 app.open http://app/sign-in", "s1 snapshot.save", "s1 session.end",
    "session.new", "s2 app.open http://app/orders", "s2 snapshot.report", "s2 session.end",
    "session.new",
  ]);
});

for (const [what, work] of [["setup", { ...BUILD, setup: `${FILE}#noButton` }], ["check", check("noButton")]] as const) {
  test(`a ${what} that fails is the app's failure, and Spul hears why`, async () => {
    const fake = new Fake(work);
    const says = `snapshot signed-in: its ${what} ${FILE}#noButton failed: no button "Sign in"`;
    await assert.rejects(startReady(fake.start, { root: ROOT }), (error) => error instanceof SpulFailure && error.message.startsWith(says));
    assert.deepEqual(fake.calls, ["session.new", 's1 snapshot.report no button "Sign in"', "s1 session.end"]);
  });
}

test("an error of Spul's own is not reported as the app's", async () => {
  const fake = new Fake({ ...BUILD, setup: `${FILE}#noBrowser` });
  await assert.rejects(startReady(fake.start, { root: ROOT }), SpulToolError);
  assert.deepEqual(fake.calls, ["session.new", "s1 session.end"]);
});

test("a function that cannot be loaded is a tool error", async () => {
  for (const [setup, why] of [["snapshots/none.ts", /cannot load snapshots\/none\.ts/], [`${FILE}#none`, /exports no function none/]] as const) {
    const fake = new Fake({ ...BUILD, setup });
    await assert.rejects(startReady(fake.start, { root: ROOT }), (error) => error instanceof SpulToolError && why.test(error.message));
    assert.deepEqual(fake.calls, ["session.new", "s1 session.end"]);
  }
});

test("a snapshot that is missing again after it was built is a tool error, not a loop", async () => {
  const fake = new Fake(BUILD, BUILD);
  await assert.rejects(startReady(fake.start, { root: ROOT }), /its setup .* ran, but/);
  assert.equal(fake.calls.at(-1), "s2 session.end");
});

test("a snapshot that an edit made another is built too", async () => {
  const fake = new Fake(BUILD, { ...BUILD, id: hash("c") }, {});
  assert.equal((await startReady(fake.start, { root: ROOT })).id, "s3");
});

test("the functions get what the suite gives them, and it ends their sessions", async () => {
  const fake = new Fake({ ...BUILD, setup: `${FILE}#signedIn` }, {});
  const ended: string[] = [];
  const given = (session: Session) => [{ open: () => session.open("http://given/") }];
  await startReady(fake.start, { root: ROOT, given, end: async (session) => ended.push(session.id) });
  assert.deepEqual(fake.calls, ["session.new", "s1 app.open http://given/", "s1 snapshot.save", "session.new"]);
  assert.deepEqual(ended, ["s1"]);
});

test("a test's own body runs in the session that started from it", async () => {
  const fake = new Fake({ ...BUILD, setup: join("client/ts/test", FILE) }, {});
  let ran: string | undefined;
  const todos: string[] = [];
  const reporter = { todo: (why: string) => todos.push(why), diagnostic: () => {} };
  await runPromoted(reporter, fake, "pays", {}, async (session) => { ran = session.id; });
  assert.deepEqual(todos, []);
  assert.equal(ran, "s2");
  assert.equal(fake.calls.at(-1), "s2 session.end");
});
