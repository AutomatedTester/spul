import assert from "node:assert/strict";
import { test } from "node:test";
import { calledByScript, holdRefresh, parseRefresh } from "../src/refresh.ts";

test("a refresh says when, and where to, as browsers read it", () => {
  for (const [content, want] of [
    ["2", { ms: 2000, url: "" }],
    [" 2.9 ", { ms: 2000, url: "" }],
    [".5", { ms: 0, url: "" }],
    ["0;url=/next", { ms: 0, url: "/next" }],
    ["5; URL = '/a b' ignored", { ms: 5000, url: "/a b" }],
    ['5, url="/quoted', { ms: 5000, url: "/quoted" }],
    ["5 /bare", { ms: 5000, url: "/bare" }],
    ["5; urls/list", { ms: 5000, url: "urls/list" }],
    ["5;", { ms: 5000, url: "" }],
    ["2147483;url=/late", { ms: 2147483000, url: "/late" }],
    ["2147484;url=/never", undefined],
    ["9999999999", undefined],
    ["", undefined],
    ["soon", undefined],
    ["5x", undefined],
  ] as const) {
    assert.deepEqual(parseRefresh(content), want, content);
  }
});

test("a stack says whether a script led to a navigation, in each browser", () => {
  const chrome = ["Error", "    at scripted (<anonymous>:1:1)", "    at <anonymous>:9:9"];
  const firefox = ["scripted@http://app.test/:1:1", "holdRefresh/<@http://app.test/:9:9"];
  // What set the listener, which Firefox adds while it is being driven.
  const setBy = ["EventListener.handleEvent*holdRefresh@http://app.test/:8:8", "install@http://app.test/:7:7"];
  for (const [lines, want] of [
    [chrome, false],
    [[...chrome, "    at http://app.test/app.js:3:3"], true],
    [firefox, false],
    [[...firefox, ...setBy], false],
    [[...firefox, "go@http://app.test/app.js:3:3"], true],
    [[...firefox, "go@http://app.test/app.js:3:3", "setTimeout handler*@http://app.test/app.js:2:2"], true],
  ] as const) {
    assert.equal(calledByScript(lines.join("\n")), want, lines.join("\n"));
  }
});

test("the browser's refresh is held, and no link or form that a script sends to the same page", () => {
  const listeners = new Map<string, (e?: any) => void>();
  const on = (type: string, cb: (e?: any) => void) => void listeners.set(type, cb);
  const win = {
    addEventListener: on,
    navigation: { addEventListener: on },
    location: { href: "http://app.test/", replace() {}, reload() {} },
    document: { querySelectorAll: () => [{ content: "1;url=/done" }] },
  };
  let now = 0;
  holdRefresh(win, () => 0, () => now);
  listeners.get("load")!();
  now = 960;
  const cancelled = (sourceElement: unknown) => {
    let is = false;
    const destination = { url: "http://app.test/done" };
    listeners.get("navigate")!({ cancelable: true, destination, sourceElement, preventDefault: () => (is = true) });
    return is;
  };
  // As short a stack as when the browser calls.
  const limit = Error.stackTraceLimit;
  Error.stackTraceLimit = 2;
  try {
    assert.equal(cancelled({}), false);
    assert.equal(cancelled(null), true);
  } finally {
    Error.stackTraceLimit = limit;
  }
});
