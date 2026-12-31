// The shop on mysql2.

import callbacks from "mysql2";
import mysql from "mysql2/promise";
import { serve } from "./shop.mjs";

const pool = mysql.createPool({ uri: process.env.DATABASE_URL, connectionLimit: 2 });
const first = (answer) => answer.then(([rows]) => rows);
const both = (on) => ({ query: (...args) => first(on.query(...args)), execute: (...args) => first(on.execute(...args)) });

await serve({
  ...both(pool),
  async one(work) {
    const connection = await pool.getConnection();
    connection.on("error", () => {});
    try {
      return await work(both(connection));
    } finally {
      connection.release();
    }
  },
  routes: {
    // Its callbacks, and its events.
    "POST /callbacks": () =>
      new Promise((resolve, reject) => {
        const connection = callbacks.createConnection(process.env.DATABASE_URL);
        connection.query("SELECT 1 AS n", (error, [{ n }]) => {
          if (error) return reject(error);
          const rows = [];
          connection
            .query({ sql: "SELECT ? AS n UNION SELECT 3", values: [2] })
            .on("result", (row) => rows.push(row.n))
            .on("end", () => connection.end(() => resolve([n, ...rows])));
        });
      }),
    "POST /named": async () => first(pool.execute({ sql: "SELECT :n AS n", namedPlaceholders: true }, { n: 5 })),
    "POST /prepared": () =>
      first(
        pool.getConnection().then(async (connection) => {
          const statement = await connection.prepare("SELECT ? AS n");
          const answers = [await statement.execute([1]), await statement.execute([2])];
          await statement.close();
          connection.release();
          return [answers.map(([[{ n }]]) => n)];
        }),
      ),
    "POST /refused": async () => mysql.createConnection("mysql://nobody:x@127.0.0.1:1/shop").catch((error) => error.code),
  },
});
