// The shop on MariaDB's own driver.

import mariadb from "mariadb";
import { serve } from "./shop.mjs";

const { hostname: host, port, username: user, pathname } = new URL(process.env.DATABASE_URL);
const options = { host, port: Number(port), user, database: pathname.slice(1), allowPublicKeyRetrieval: true };
const pool = mariadb.createPool({ ...options, connectionLimit: 2 });

await serve({
  query: (...args) => pool.query(...args),
  execute: (...args) => pool.execute(...args),
  async one(work) {
    const connection = await pool.getConnection();
    connection.on("error", () => {});
    try {
      return await work(connection);
    } finally {
      await connection.release();
    }
  },
  routes: {
    "POST /batch": async () => pool.batch("INSERT INTO orders (item) VALUES (?)", [["a"], ["b"]]),
    "POST /stream": () =>
      pool.getConnection().then(async (connection) => {
        const rows = [];
        for await (const row of connection.queryStream("SELECT 1 AS n UNION SELECT 2")) rows.push(row.n);
        await connection.release();
        return rows;
      }),
    "POST /named": async () => pool.query({ sql: "SELECT :n AS n", namedPlaceholders: true }, { n: 5 }),
    "POST /prepared": async () => {
      const connection = await pool.getConnection();
      const statement = await connection.prepare("SELECT ? AS n");
      const answers = [await statement.execute([1]), await statement.execute([2])];
      statement.close();
      await connection.release();
      return answers.map(([{ n }]) => n);
    },
    "POST /refused": async () => mariadb.createConnection({ ...options, port: 1 }).catch((error) => error.code),
  },
});
