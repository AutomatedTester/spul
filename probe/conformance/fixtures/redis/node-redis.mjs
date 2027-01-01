// The shop of ioredis.mjs, on the other client for Redis: `redis`.

import { createServer } from "node:http";
import { Queue } from "bullmq";
import { createClient, createClientPool, createCluster, defineScript } from "redis";

const url = process.env.REDIS_URL;
const connect = async (client) => {
  client.on("error", (error) => console.error(error));
  await client.connect();
  return client;
};

/** Lets a visitor in, unless there were too many of late. */
const admit = defineScript({
  NUMBER_OF_KEYS: 1,
  SCRIPT: `local n = redis.call("INCR", KEYS[1])
           if n == 1 then redis.call("PEXPIRE", KEYS[1], ARGV[1]) end
           return n <= tonumber(ARGV[2]) and 1 or 0`,
  parseCommand(parser, visitor, within, most) {
    parser.pushKey(visitor);
    parser.push(String(within), String(most));
  },
  transformReply: (reply) => reply,
});
const twice = defineScript({
  NUMBER_OF_KEYS: 1,
  SCRIPT: `return redis.call("INCRBY", KEYS[1], 2)`,
  parseCommand: (parser, key) => parser.pushKey(key),
  transformReply: (reply) => reply,
});

const redis = await connect(createClient({ url, scripts: { admit } }));
const pool = await connect(createClientPool({ url }, { minimum: 1, maximum: 1 }));
const consumer = await connect(redis.duplicate());
const parcels = [];
let tries = 0;
new Queue("mail", { connection: { url } });
/** One that makes sure of its connection. */
const watchful = await connect(createClient({ url, pingInterval: 10 }));

const routes = {
  // A cache that the shop can do without, whose server is away.
  "POST /cache": async () => void createClient({ url: "redis://127.0.0.1:1" }).on("error", () => tries++).connect(),
  "POST /tries": async () => tries,
  "POST /carts": async ({ cart, items }) => {
    await redis.hSet(`cart:${cart}`, items);
    return redis.hGetAll(`cart:${cart}`);
  },
  "POST /products": async ({ product }) => {
    const cached = await redis.get(`product:${product}`);
    if (cached) return JSON.parse(cached);
    const found = { product, price: 7 };
    await redis.set(`product:${product}`, JSON.stringify(found), { EX: 60 });
    return found;
  },
  "POST /admit": async ({ visitor }) => redis.admit(`visits:${visitor}`, 60_000, 2),
  "POST /admit/two": async ({ visitor }) => redis.multi().admit(`visits:${visitor}`, 60_000, 2).admit(`visits:${visitor}`, 60_000, 2).exec(),
  "POST /pipeline": async () => {
    const all = [redis.incr("views"), redis.get("missing"), redis.lPush("views", "x")];
    return (await Promise.allSettled(all)).map((it) => it.value ?? it.reason?.message ?? null);
  },
  "POST /pipeline/one": async () => redis.multi().incr("views").get("missing").execAsPipeline(),
  "POST /pipeline/fails": async () => redis.multi().incr("views").lPush("views", "x").execAsPipeline().catch((error) => error.message),
  "POST /checkout": async ({ cart }) => {
    await redis.watch(`cart:${cart}`);
    const [, left] = await redis.multi().rPush("orders", String(cart)).del(`cart:${cart}`).exec();
    return left;
  },
  "POST /checkout/now": async ({ cart }) => (await redis.multi().rPush("orders", String(cart)).del(`cart:${cart}`).exec())[1],
  // Someone else changed the cart in between.
  "POST /checkout/late": async ({ cart }) => {
    await redis.watch(`cart:${cart}`);
    await consumer.hSet(`cart:${cart}`, "late", "1");
    return redis.multi().rPush("orders", String(cart)).exec().catch((error) => error.constructor.name);
  },
  "POST /wrong": async () => redis.set("name", "ada").then(() => redis.incr("name")).catch((error) => error.message),
  "POST /groups": async () => redis.xGroupCreate("stream", "readers", "$", { MKSTREAM: true }),
  // As the libraries do that work with any client.
  "POST /raw": async () => [await redis.sendCommand(["SET", "k", "s3cret"]), await redis.sendCommand(["LCS", "k", "s3cret", "LEN"])],
  "POST /pool": async ({ keys }) => Promise.all(keys.map((key) => pool.get(key))),
  "POST /pings": async () => void (await new Promise((resolve) => watchful.once("ping-interval", resolve))),
  "POST /mail/last": async () => redis.get("bull:mail:id"),
  // Two commands of which Redis takes one.
  "POST /mixed": async () => redis.multi().set("name", "ada").incr("name").exec().catch((error) => error.replies.length),
  "POST /by-hand": async () => {
    const ask = (...args) => consumer.sendCommand(args);
    const given = [ask("MULTI"), ask("SET", "a", "1"), ask("BLPOP", "none", "9"), ask("EXEC"), ask("MULTI"), ask("SET", "b", "1"), ask("DISCARD")];
    return (await Promise.all(given))[3];
  },
  // Waits for the next parcel, for so many seconds at most.
  "POST /parcels/next": async ({ seconds }) => (await consumer.blPop("parcels", seconds))?.element ?? null,
  "POST /parcels/stream": async ({ ms }) => consumer.xRead({ key: "scans", id: "$" }, { COUNT: 1, BLOCK: ms }),
  "POST /parcels/never": async () => Promise.all([-1, "soon"].map((seconds) => consumer.blPop("parcels", seconds).catch((error) => error.message))),
  "POST /parcels/first": async ({ seconds }) => (await consumer.asap().blPop("parcels", seconds))?.element ?? null,
  // The customer goes away.
  "POST /parcels/off": async ({ seconds }) => {
    const gone = new AbortController();
    const next = consumer.withCommandOptions({ abortSignal: gone.signal, rejectInFlight: true }).blPop("parcels", seconds);
    setImmediate(() => setImmediate(() => gone.abort()));
    return next.catch((error) => error.constructor.name);
  },
  "POST /parcels/count": async () => consumer.lLen("parcels"),
  // Someone who may not ask who is connected.
  "POST /parcels/guest": async ({ seconds }) => {
    await redis.sendCommand(["ACL", "SETUSER", "guest", "on", "nopass", "~*", "+@all", "-client"]);
    const guest = await connect(redis.duplicate({ username: "guest", password: "any" }));
    await guest.get("a");
    return guest.blPop("parcels", seconds);
  },
  "POST /parcels/wait": async ({ seconds }) => {
    consumer.blPop("parcels", seconds).then((parcel) => parcels.push(parcel?.element ?? "none"));
  },
  "POST /parcels/seen": async () => parcels,
  "POST /parcels": async ({ parcel }) => redis.rPush("parcels", parcel),
  "POST /parcels/both": async () => {
    const both = [consumer.blPop("express", 5), consumer.blPop("parcels", 3), consumer.incr("rounds")];
    for (const it of both) it.then((got) => parcels.push(got ?? "none"));
  },
  "POST /parcels/batch": async () =>
    void consumer.multi().blPop("express", 2).set("round", "1").blPop("parcels", 1).execAsPipeline().then((all) => parcels.push(...all.map((got) => got ?? "none"))),
  "POST /parcels/each": async () => {
    await redis.xGroupCreate("scans", "BLOCK", "$", { MKSTREAM: true });
    await redis.multi().blPop("parcels", 9).exec();
    const reads = [
      () => consumer.xReadGroup("BLOCK", "ada", { key: "scans", id: ">" }, { COUNT: 1, BLOCK: 1000 }),
      () => consumer.bzPopMin("ranks", 1),
      () => consumer.brPop(["a", "b"], 1),
      () => consumer.blMove("a", "b", "LEFT", "RIGHT", 1),
      () => consumer.blmPop(1, ["a", "b"], "LEFT"),
    ];
    for (const read of reads) parcels.push((await read()) ?? "none");
  },
  "POST /cluster": async () => {
    const cluster = createCluster({ rootNodes: [{ url: process.env.CLUSTER_URL }], scripts: { twice } });
    await connect(cluster);
    try {
      const all = await cluster.multi().twice("n").get("n").exec();
      return [await cluster.twice("n"), ...all];
    } finally {
      cluster.destroy();
    }
  },
  "POST /subscribe": async () => {
    const news = await connect(redis.duplicate());
    await news.subscribe("news", () => {});
  },
};

const server = createServer(async (req, res) => {
  let body = "";
  for await (const chunk of req) body += chunk;
  res.setHeader("content-type", "application/json");
  try {
    res.end(JSON.stringify((await routes[`${req.method} ${req.url}`](JSON.parse(body))) ?? null));
  } catch (error) {
    console.error(error);
    res.statusCode = 500;
    res.end(JSON.stringify({ error: error.message }));
  }
});
server.listen(Number(process.env.PORT), "127.0.0.1", () => console.log(`listening ${server.address().port}`));
