// @live spul-daemon: a real Spul daemon runs the sample on Mongoose, on a MongoDB database of its own.
import assert from "node:assert/strict";
import type { Session } from "../../../../../client/ts/src/index.ts";
import { asked, returnsSuite } from "../returns.ts";

const test = returnsSuite("mongoose");

test("mongoose: a parcel that is received twice is traced to the command behind it", async (session, { finish, withBug, compare }) => {
  /** Receives a parcel twice, and gives the answer to the second. */
  const twice = async (on: Session): Promise<number | undefined> => {
    const post = async (path: string, body?: unknown) => {
      const reply = await on.send("returns-mongoose", { method: "POST", path, ...(body === undefined ? {} : { body }) });
      return reply.outcome === "answered" ? reply.status : undefined;
    };
    assert.equal(await post("/returns", asked), 201);
    assert.equal(await post("/returns/1/received"), 200);
    return post("/returns/1/received");
  };
  assert.equal(await twice(session), 409);
  const baseline = await finish();

  // The update no longer asks whether the parcel is awaited.
  const app = "probe/conformance/samples/mongoose";
  const bad = await withBug({ app, file: `${app}/dist/returns/repository.js`, was: '{ _id: id, status: "awaiting_parcel" }', now: "{ _id: id }" });
  assert.equal(await twice(bad), 200);
  const run = await finish();

  const { outcome, first } = await compare(run, baseline);
  assert.equal(outcome, "diverged");
  assert.match(first!.line, /update returns \{_id\}/);
});
