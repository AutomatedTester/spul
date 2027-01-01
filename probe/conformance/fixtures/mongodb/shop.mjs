// A shop that keeps its orders in MongoDB, through the driver alone or
// (`MONGOOSE`) through Mongoose. It knows nothing of Spul.

import { createServer } from "node:http";
import { MongoClient, ObjectId } from "mongodb";
import mongoose from "mongoose";

const client = new MongoClient(process.env.MONGODB_URI, { maxPoolSize: 5 });
const db = client.db();
const [orders, lines] = [db.collection("orders"), db.collection("lines")];
/** One connection, for which everyone waits. */
const narrow = new MongoClient(process.env.MONGODB_URI, { maxPoolSize: 1 });

const Order = mongoose.model("Order", new mongoose.Schema({ customer: String, placed: { type: Date, default: () => new Date() } }));
if (process.env.MONGOOSE) {
  await mongoose.connect(process.env.MONGODB_URI, { heartbeatFrequencyMS: 500 });
}

const unhandled = [];
process.on("unhandledRejection", (error) => unhandled.push(error.name));
const seen = [];
let changes;

const routes = {
  "/orders": async ({ customer }) => {
    const { insertedId } = await orders.insertOne({ customer, total: 7 });
    return { id: insertedId, made: insertedId.getTimestamp() };
  },
  "/find": async ({ filter, options }) => (await orders.find(filter, options).toArray()).length,
  // Who signs in is signed in for an hour.
  "/sign-in": async ({ customer }) => {
    await db.collection("sessions").createIndex({ began: 1 }, { expireAfterSeconds: 3600 });
    await db.collection("sessions").insertOne({ customer, began: new Date() });
  },
  "/signed-in": async () => db.collection("sessions").distinct("customer"),
  "/reads": async () => [
    await orders.countDocuments({ total: { $gt: 1 } }),
    await orders.estimatedDocumentCount(),
    await orders.distinct("customer", { total: 7 }),
    (await orders.aggregate([{ $match: { customer: "ada" } }, { $group: { _id: "$total", n: { $sum: 1 } } }, { $sort: { n: 1 } }]).toArray()).length,
  ],
  "/writes": async () => {
    await orders.insertMany([{ _id: 1 }, { _id: 2 }]);
    await orders.updateMany({ _id: { $in: [1, 2] } }, { $set: { status: "4111" } });
    await orders.updateOne({ _id: 3 }, { $set: { status: "new" } }, { upsert: true });
    await orders.findOneAndUpdate({ _id: 9 }, { $set: { status: "none" } });
    await orders.findOneAndDelete({ _id: 3 });
    await orders.bulkWrite([{ updateOne: { filter: { _id: 1 }, update: { $set: { a: 1 } } } }, { updateOne: { filter: { status: "4111", _id: 2 }, update: { $set: { a: 1 } } } }]);
    await orders.deleteMany({ $or: [{ _id: 1 }, { _id: 2 }] });
  },
  "/bulk": async () => {
    const insert = (collection) => ({ name: "insertOne", namespace: `${db.databaseName}.${collection}`, document: { secret: 1 } });
    await client.bulkWrite([insert("orders"), insert("lines"), insert("orders")]);
  },
  "/fails": async () => {
    await orders.insertOne({ _id: 1 });
    const twice = await orders.insertOne({ _id: 1 }).catch((error) => error.code);
    const wrong = await orders.find({ $no: 1 }).toArray().catch((error) => error.code);
    const some = await orders.insertMany([{ _id: 2 }, { _id: 1 }]).catch((error) => error.code);
    return [twice, wrong, some];
  },
  "/unheard": async () => void (await orders.insertOne({ total: 1 }, { writeConcern: { w: 0 } })),
  "/pay": async ({ stop }) =>
    client.withSession((session) =>
      session.withTransaction(async () => {
        await orders.insertOne({ total: 1 }, { session });
        await lines.insertOne({ sku: "cup" }, { session });
        if (stop) await session.abortTransaction();
      }),
    ).then(() => orders.countDocuments()),
  "/narrow": async ({ n }) => narrow.db().collection(`c${n}`).findOne({ n }),
  // One gives up before there is a connection for it.
  "/gives-up": async () => {
    const stop = new AbortController();
    let asked = 0;
    narrow.on("connectionCheckOutStarted", () => ++asked === 2 && setImmediate(() => stop.abort()));
    const c = narrow.db().collection("c");
    const first = c.findOne({ n: 1 });
    const second = c.findOne({ n: 2 }, { signal: stop.signal }).catch((error) => error.name);
    await first;
    return second;
  },
  // A client is closed while it opens its connections.
  "/closes": async () => {
    const brief = new MongoClient(process.env.MONGODB_URI);
    await brief.connect();
    const opens = new Promise((resolve) => brief.once("connectionCreated", resolve));
    const asked = Promise.allSettled([1, 2, 3].map((n) => brief.db().collection("c").findOne({ n })));
    await opens;
    await brief.close(true);
    await asked;
  },
  // Nobody hears that this fails.
  "/nowhere": async () => void new MongoClient("mongodb://127.0.0.1:1", { serverSelectionTimeoutMS: 50 }).connect(),
  "/unhandled": async () => unhandled,
  "/user": async () => db.command({ dropUser: "ada" }).catch((error) => error.code),
  // Nobody waits for it either.
  "/pays-later": async () => {
    void client.withSession((session) => session.withTransaction(() => orders.insertOne({ total: 1 }, { session })));
  },
  "/watch": async () => {
    changes = orders.watch([], { maxAwaitTimeMS: 100 });
    changes.on("change", (change) => seen.push(change.operationType));
    await new Promise((resolve) => changes.once("init", resolve) && changes.once("resumeTokenChanged", resolve));
  },
  "/seen": async () => seen,
  "/mongoose": async () => {
    const { placed } = await Order.create({ customer: "ada" });
    return { placed, found: (await Order.findOne({ customer: "ada" })).customer };
  },
  "/mongoose/pay": async () => {
    const { readyState } = mongoose.connection;
    await mongoose.connection.transaction((session) => Order.create([{ customer: "bo" }], { session }));
    return { readyState, orders: await Order.countDocuments() };
  },
  // A job of the service's own, which nobody waits for.
  "/later": async () => {
    setTimeout(async () => {
      for (let n = 0; n < 5; n++) await lines.insertOne({ n });
    }, 1000);
  },
  "/id": async () => new ObjectId(),
};

const server = createServer(async (request, response) => {
  let body = "";
  for await (const chunk of request) body += chunk;
  try {
    const answer = await routes[request.url](JSON.parse(body || "{}"));
    response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(answer ?? null));
  } catch (error) {
    console.error(error);
    response.writeHead(500).end(JSON.stringify(String(error)));
  }
});
server.listen(Number(process.env.PORT), "127.0.0.1", () => console.log(`listening ${server.address().port}`));
