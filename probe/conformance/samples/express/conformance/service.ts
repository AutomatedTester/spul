// The sample's app with the paths that the conformance suite asks every
// service for (probe/conformance/fixtures/README.md), each written as a
// route of this app would be. What the app itself does runs in front of
// them: its middleware, its logger and its clients.

import http from "node:http";
import https from "node:https";
import net, { type AddressInfo } from "node:net";
import { readFileSync } from "node:fs";
import { text as textOf } from "node:stream/consumers";
import { setTimeout as sleep } from "node:timers/promises";
import axios from "axios";
import express, { Router } from "express";
import { Pool } from "pg";
import { pino } from "pino";
import { createApp } from "../src/app.ts";
import { ParcelsApi } from "../src/carrier.ts";
import { PostgresReturns } from "../src/returns/repository.ts";

interface Job {
  queued(): void;
  cancelled(): void;
  run<T>(fn: () => Promise<T>): Promise<T>;
}
/** What the probe adds, where it is loaded. */
const spul = (globalThis as { __spulService?: { declare(id: string): () => void; job(queue: string, kind: string, id: string): Job } }).__spulService;

const pool = new Pool({ connectionString: process.env.DATABASE_URL });
const declared = new Map<string, () => void>();
const paths = Router();
const q = (value: unknown) => (typeof value === "string" ? value : "");

paths.get("/hello", (_req, res) => void res.type("text").send("hello"));
paths.get("/pid", (_req, res) => void res.type("text").send(String(process.pid)));
paths.get("/status", (req, res) => void res.status(Number(q(req.query.code))).type("text").send("status"));
paths.get("/now", (_req, res) => void res.json({ now: Date.now(), monotonic: performance.now() }));
paths.get("/random", (_req, res) => void res.json({ random: Math.random() }));
paths.get("/later", async (req, res) => {
  await sleep(Number(q(req.query.ms)));
  res.type("text").send(`later ${q(req.query.ms)}`);
});

async function call(target: string, via: string): Promise<string> {
  if (!via) return (await axios.get<string>(target, { responseType: "text" })).data;
  const secure = target.startsWith("https:");
  const own = () => (secure ? new https.Agent({ ca: readFileSync(process.env.OTHER_CA!) }) : new http.Agent());
  const answer = await new Promise<http.IncomingMessage>((resolve, reject) => {
    (secure ? https : http).get(target, via === "own" ? { agent: own() } : {}, resolve).on("error", reject);
  });
  return textOf(answer);
}
paths.get("/call", async (req, res) => {
  res.type("text").send(await call(q(req.query.url), q(req.query.via)));
});
paths.post("/call", express.text({ type: () => true }), async (req, res) => {
  res.type("text").send(await call(req.body as string, q(req.query.via)));
});

paths.get("/connect", (req, res) => {
  const socket = net.connect(Number(q(req.query.port)), q(req.query.host), () => {
    socket.destroy();
    res.type("text").send("connected");
  });
  socket.on("error", (error) => res.status(502).type("text").send(String(error)));
});

paths.get("/declare", (req, res) => {
  const id = q(req.query.id);
  declared.set(id, spul?.declare(id) ?? (() => {}));
  res.type("text").send("declared");
});
paths.get("/end", (req, res) => {
  declared.get(q(req.query.id))?.();
  res.type("text").send("ended");
});

paths.get("/job", (req, res) => {
  const job = spul?.job("jobs", "send-receipt", q(req.query.id));
  job?.queued();
  res.status(202).type("text").send("queued");
  const work = async () => {
    if (req.query.fail) throw new Error("boom");
  };
  setTimeout(() => {
    if (req.query.cancel) job?.cancelled();
    else (job ? job.run(work) : work()).catch(() => {});
  }, Number(q(req.query.ms)));
});

paths.get("/query", async (_req, res) => {
  const selected = await pool.query(
    `SELECT id, name
       FROM items
      WHERE id > $1`,
    [1],
  );
  const updated = await pool.query(
    `UPDATE items
        SET name = name
      WHERE id <= $1`,
    [2],
  );
  res.json({ selected: selected.rowCount, updated: updated.rowCount });
});
paths.get("/sleep", async (req, res) => {
  await pool.query("SELECT pg_sleep($1)", [Number(q(req.query.s))]);
  res.type("text").send("slept");
});

const app = createApp({
  returns: new PostgresReturns(pool),
  carrier: new ParcelsApi("https://api.parcels.example", "test-key"),
  logger: pino({ level: "silent" }),
  healthy: async () => {},
  more: paths,
});
const server = app.listen(Number(process.env.PORT ?? 0), "127.0.0.1", () => {
  console.log(`listening ${(server.address() as AddressInfo).port}`);
});
