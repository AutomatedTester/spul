import assert from "node:assert/strict";
import { describe, test } from "node:test";
import { pino } from "pino";
import request from "supertest";
import { createApp } from "../src/app.ts";
import type { Carrier } from "../src/carrier.ts";
import type { Returns } from "../src/returns/repository.ts";
import type { NewReturn, Return } from "../src/returns/schema.ts";

/** Returns kept in memory. */
function memory(): Returns {
  const all: Return[] = [];
  const find = async (id: number) => all.find((one) => one.id === id);
  return {
    find,
    async create(asked) {
      const created: Return = { ...asked, id: all.length + 1, status: "label_pending", label_url: null, created_at: new Date(0), received_at: null };
      all.push(created);
      return { ...created };
    },
    list: async (order) => all.filter((one) => order === undefined || one.order === order),
    async labelled(id, label_url) {
      Object.assign((await find(id))!, { label_url, status: "awaiting_parcel" });
    },
    async received(id) {
      const found = (await find(id))!;
      if (found.status !== "awaiting_parcel") return false;
      Object.assign(found, { status: "received", received_at: new Date(0) });
      return true;
    },
  };
}

const working: Carrier = { bookLabel: async ({ id }) => `https://labels.example/${id}.pdf` };
const down: Carrier = { bookLabel: () => Promise.reject(new Error("down")) };
const asked: NewReturn = { order: 1001, email: "sam@example.com", reason: "damaged", items: [{ sku: "MUG", quantity: 1 }] };

const api = (carrier = working) =>
  request(createApp({ returns: memory(), carrier, logger: pino({ level: "silent" }), healthy: async () => {} }));

describe("the returns API", () => {
  test("a return comes with its label", async () => {
    const answer = await api().post("/returns").send(asked).expect(201).expect("location", "/returns/1");
    assert.equal(answer.body.status, "awaiting_parcel");
    assert.equal(answer.body.label_url, "https://labels.example/1.pdf");
  });

  test("a return stands though the carrier is down", async () => {
    const service = api(down);
    const answer = await service.post("/returns").send(asked).expect(201);
    assert.equal(answer.body.status, "label_pending");
    await service.post("/returns/1/label").expect(502);
    await service.post("/returns/1/received").expect(409);
  });

  test("a label is booked once the carrier is back", async () => {
    let up = false;
    const service = api({ bookLabel: (booked) => (up ? working : down).bookLabel(booked) });
    await service.post("/returns").send(asked).expect(201);
    up = true;
    const answer = await service.post("/returns/1/label").expect(200);
    assert.equal(answer.body.status, "awaiting_parcel");
  });

  test("each field that is wrong is named", async () => {
    const wrong = { order: 0, email: "sam", reason: "bored", items: [asked.items[0], asked.items[0]] };
    const answer = await api().post("/returns").send(wrong).expect(400);
    assert.deepEqual(Object.keys(answer.body.error.fields), ["order", "email", "reason", "items"]);
  });

  test("a parcel is received once", async () => {
    const service = api();
    await service.post("/returns").send(asked);
    await service.post("/returns/1/received").expect(200);
    await service.post("/returns/1/received").expect(409);
  });

  test("what is not there is a 404, and what is no JSON a 400", async () => {
    await api().get("/returns/9").expect(404);
    await api().get("/refunds").expect(404);
    await api().post("/returns").type("json").send("{").expect(400);
  });
});
