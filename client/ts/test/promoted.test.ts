// A promoted test (session.promote, spec/agents.md) runs its body in a
// session of its own, ends the session whatever happens, and reports a
// tool error, including capability_denied, as a TODO, never as a pass or
// a fail of the app.
import { test } from "node:test";
import assert from "node:assert/strict";
import { expect, runPromoted, Session, SpulClient, SpulError, SpulFailure, SpulToolError, type Caller, type Method, type Methods } from "../src/index.ts";

class Fake implements Caller {
  readonly calls: { method: Method; params: unknown }[] = [];
  readonly endFails: boolean;
  constructor(endFails = false) {
    this.endFails = endFails;
  }
  call<M extends Method>(method: M, params: Methods[M]["params"]): Promise<Methods[M]["result"]> {
    this.calls.push({ method, params });
    if (method === "session.end" && this.endFails) return Promise.reject(new SpulToolError("daemon gone"));
    const result: unknown = method === "session.new" ? { session: "s1", run: "r1" } : {};
    return Promise.resolve(result as Methods[M]["result"]);
  }
}

function context() {
  const todos: string[] = [];
  return { todos, t: { todo: (why: string) => todos.push(why), diagnostic: () => {} } };
}

test("a promoted test runs in a session named after it and ends it", async () => {
  const caller = new Fake();
  const { t, todos } = context();
  let seen: string | undefined;
  await runPromoted(t, caller, "pays", { test: "@app::pays" }, async (session) => {
    seen = session.id;
    await session.open("http://localhost/");
  });
  assert.equal(seen, "s1");
  assert.deepEqual(
    caller.calls.map((c) => c.method),
    ["session.new", "app.open", "session.end"],
  );
  assert.deepEqual(caller.calls[0]?.params, { test: "@app::pays" });
  assert.deepEqual(caller.calls.at(-1)?.params, { session: "s1" });
  assert.deepEqual(todos, []);
});

test("a promoted browserless test starts a browserless session", async () => {
  const caller = new Fake();
  const { t } = context();
  await runPromoted(t, caller, "prices", { test: "@app::prices", client: "none" }, async () => {});
  assert.deepEqual(caller.calls[0]?.params, { test: "@app::prices", client: "none" });
});

test("an app failure fails the test, and the session still ends", async () => {
  const caller = new Fake();
  const { t } = context();
  await assert.rejects(
    runPromoted(t, caller, "pays", {}, async () => {
      throw new SpulFailure("Pay is disabled");
    }),
    SpulFailure,
  );
  assert.deepEqual(caller.calls.at(-1), { method: "session.end", params: { session: "s1", failed: true } });
});

test("a check of the test's own that fails is the session's failure too, which Spul could not see", async () => {
  const caller = new Fake();
  const { t } = context();
  await assert.rejects(
    runPromoted(t, caller, "pays", {}, () => Promise.resolve(assert.equal("12.00", "10.00"))),
    assert.AssertionError,
  );
  assert.deepEqual(caller.calls.at(-1), { method: "session.end", params: { session: "s1", failed: true } });
});

test("a code is on the error, and in the message that a test runner reports", async () => {
  const data = { kind: "tool_error", error_code: "no-browser", candidates: [], next: [] } as const;
  const error = new SpulError({ code: -32000, message: "none here", data: { ...data, candidates: [], next: [] } });
  assert.equal(error.errorCode, "no-browser");
  assert.equal(error.message, "error[no-browser]: none here");
  const caller = new Fake();
  const { t, todos } = context();
  await runPromoted(t, caller, "pays", {}, async () => {
    throw error;
  });
  assert.deepEqual(todos, ["tool_error: tool_error: error[no-browser]: none here"]);
});

test("a failed assertion has its code", async () => {
  const caller: Caller = {
      call: (async (method: Method) => method === "session.new" ? { session: "s-1", run: "r-1" } : ({ outcome: "fail", detail: "nothing in [world] answers GET /a", error_code: "request-not-answered" })) as Caller["call"],
  };
  const session = await Session.start(caller, {});
  await assert.rejects(expect(session.app.role("status")).toBeVisible(), (error: unknown) => {
    assert.ok(error instanceof SpulFailure);
    assert.equal(error.errorCode, "request-not-answered");
    assert.equal(error.message, "error[request-not-answered]: nothing in [world] answers GET /a");
    return true;
  });
});

test("no daemon to connect to is a tool error with a code", async () => {
  await assert.rejects(SpulClient.connect("ws://127.0.0.1:1"), (error: unknown) => {
    assert.ok(error instanceof SpulToolError);
    assert.equal(error.errorCode, "no-daemon");
    return true;
  });
});

for (const [what, error] of [
  ["a tool error", new SpulToolError("browser gone")],
  ["not_implemented", new SpulError({ code: -32001, message: "clock.advance is not implemented", data: { kind: "not_implemented", candidates: [], next: [] } })],
  ["capability_denied", new SpulError({ code: -32014, message: "needs pass_through", data: { kind: "capability_denied", candidates: [], choices: [{ value: "pass_through" }], next: [] } })],
] as const) {
  test(`${what} is a TODO, not a pass or a fail`, async () => {
    const caller = new Fake();
    const { t, todos } = context();
    await runPromoted(t, caller, "pays", {}, async () => {
      throw error;
    });
    assert.equal(todos.length, 1);
    // How `spul test` tells it from a test skipped on purpose.
    assert.match(todos[0] ?? "", new RegExp(`^tool_error: .*${error.message}`));
    assert.deepEqual(caller.calls.at(-1), { method: "session.end", params: { session: "s1" } });
  });
}

test("an app failure is not hidden by a session that then fails to end", async () => {
  const caller = new Fake(true);
  const { t, todos } = context();
  await assert.rejects(
    runPromoted(t, caller, "pays", {}, async () => {
      throw new SpulFailure("Pay is disabled");
    }),
    SpulFailure,
  );
  assert.deepEqual(todos, []);
});

test("a session that fails to end after a passing body is a TODO", async () => {
  const caller = new Fake(true);
  const { t, todos } = context();
  await runPromoted(t, caller, "pays", {}, async () => {});
  assert.equal(todos.length, 1);
  assert.match(todos[0] ?? "", /daemon gone/);
});

test("a promoted test's session records the inputs its test script runs on", async () => {
  const caller = new Fake();
  const { t } = context();
  const depHash = `sha256:${"a".repeat(64)}`;
  await runPromoted(t, caller, "pays", { test: "@app::pays", depHash }, async () => {});
  assert.deepEqual(caller.calls[0]?.params, { test: "@app::pays", dep_hash: depHash });
});
