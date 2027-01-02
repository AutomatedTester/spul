import assert from "node:assert/strict";
import { test } from "node:test";
import { keysFor, partsOf } from "../src/dates.ts";

const NAMES: Record<string, string> = { "\uE012": "<", "\uE014": ">", "\uE013": "up", "\uE015": "down", "\uE003": "x" };
const keys = (parts: string[], value: string, firefox = false) =>
  keysFor(parts, value, firefox).map((k) => NAMES[k] ?? k).join("");

test("the parts stand in the order of the language", () => {
  assert.deepEqual(partsOf("date", "en-US", false, false), ["month", "day", "year"]);
  assert.deepEqual(partsOf("date", "en-GB", false, false), ["day", "month", "year"]);
  assert.deepEqual(partsOf("date", "ja", false, false), ["year", "month", "day"]);
  assert.deepEqual(partsOf("time", "en-US", true, false), ["hour", "minute", "second", "dayPeriod"]);
  assert.deepEqual(partsOf("time", "ko", false, false), ["dayPeriod", "hour", "minute"]);
  assert.deepEqual(partsOf("time", "de", true, true), ["hour", "minute", "second", "fractionalSecond"]);
  assert.deepEqual(partsOf("datetime-local", "de", false, false), ["day", "month", "year", "hour", "minute"]);
  assert.deepEqual(partsOf("month", "en-US", false, false), ["month", "year"]);
  assert.deepEqual(partsOf("week", "en-US", false, false), ["week", "year"]);
  assert.deepEqual(partsOf("week", "ja", false, false), ["year", "week"]);
  // Inputs have the Gregorian calendar, whatever people use there.
  assert.deepEqual(partsOf("date", "fa-IR", false, false), ["year", "month", "day"]);
});

test("the keys empty every part, and then set each", () => {
  assert.equal(keys(["day", "month", "year"], "2026-12-31"), "<<x>x>x><<>>2026<<>12<<31");
  assert.equal(keys(["week", "year"], "2026-W05"), "<x>x><>2026<05");
  assert.equal(keys(["hour", "minute"], ""), "<x>x>");
});

test("a half of the day is set before its hour, but for Firefox, which tells it from that", () => {
  const parts = ["hour", "minute", "dayPeriod"];
  assert.equal(keys(parts, "14:30"), "<<x>x>x><<>>down<<02<<>30");
  assert.equal(keys(parts, "00:05"), "<<x>x>x><<>>up<<12<<>05");
  assert.equal(keys(parts, "14:30", true), "<<x>x>x><<14<<>30");
});
