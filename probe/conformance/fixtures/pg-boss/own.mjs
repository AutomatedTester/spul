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

const db = Object.freeze({ executeSql: (text, values) => pool.query(text, values) });
const clock = Object.freeze(new Clock());
const boss = new Shop({ db, clock });
boss.on("error", (error) => console.error(error));
await boss.start();
await boss.createQueue("receipt");
await boss.work("receipt", { pollingIntervalSeconds: 0.5 }, async () => {});

const server = createServer(async (_req, res) => {
  res.end(JSON.stringify({ job: await boss.send("receipt", {}) }));
});
server.listen(Number(process.env.PORT), "127.0.0.1", () => console.log(`listening ${server.address().port}`));
