// A shop that has made pg-boss its own: it extends it, gives it the database
// and the clock, and changes neither. It runs its jobs where it takes orders.

import { EventEmitter } from "node:events";
import { createServer } from "node:http";
import pg from "pg";
import { PgBoss } from "pg-boss";

const pool = new pg.Pool({ connectionString: process.env.DATABASE_URL });

class Shop extends PgBoss {
  constructor(options) {
    super(options);
    this.open = true;
  }
}

// Set once it opens: nobody may ask before.
class Till extends EventEmitter {
  get start() {
    throw new Error("the till is closed");
  }
}
new Till();

class Clock {
  #ahead = 0;
  now() {
    return Date.now() + this.#ahead;
  }
  setTimeout(fn, ms) {
    return setTimeout(fn, ms + this.#ahead);
  }
  clearTimeout(handle) {
    clearTimeout(handle);
  }
  setInterval(fn, ms) {
    return setInterval(fn, ms + this.#ahead);
  }
  clearInterval(handle) {
    clearInterval(handle);
  }
}

let down = false;
const db = Object.freeze({
  async executeSql(text, values) {
    if (down) {
      down = false;
      throw new Error("the database is down");
    }
    return pool.query(text, values);
  },
});
const clock = Object.freeze(new Clock());
const boss = new Shop({ db, clock });
boss.on("error", (error) => pool.query("INSERT INTO undelivered (email) VALUES ($1)", [error.message]));
await boss.start();
await boss.createQueue("receipt");
await boss.work("receipt", { pollingIntervalSeconds: 0.5 }, async () => {
  await pool.query("UPDATE orders SET receipt_sent = true");
  await boss.getDb().executeSql("SELECT count(*) FROM orders");
});

const server = createServer(async (req, res) => {
  if (req.url === "/outages") {
    down = true;
    return res.end("{}");
  }
  // On a connection that pg-boss opened, as every one of the pool so far.
  if (req.url === "/tills") {
    const till = await pool.connect();
    const heard = new Promise((resolve, reject) => {
      till.once("notification", ({ payload }) => pool.query("SELECT $1 AS till", [payload]).then(resolve, reject));
    });
    await till.query("LISTEN tills");
    await till.query("NOTIFY tills, 'open'");
    await heard;
    till.release();
    return res.end("{}");
  }
  // A pg-boss from before it had a clock is not followed, and names its
  // connections so.
  if (req.url === "/older") {
    const older = new pg.Client({ connectionString: process.env.DATABASE_URL, application_name: "pgboss" });
    await older.connect();
    await older.query("SELECT version FROM pgboss.version");
    await older.end();
    return res.end("{}");
  }
  res.end(JSON.stringify({ job: await boss.send("receipt", {}) }));
});
server.listen(Number(process.env.PORT), "127.0.0.1", () => console.log(`listening ${server.address().port}`));
