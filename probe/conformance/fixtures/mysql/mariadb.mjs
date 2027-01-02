// The shop on MariaDB's own driver.

import mariadb from "mariadb";
import callbacks from "mariadb/callback";
import { writeFileSync } from "node:fs";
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
    "POST /preparedNamed": async () => {
      const connection = await mariadb.createConnection({ ...options, namedPlaceholders: true });
      const statement = await connection.prepare("SELECT :n AS n");
      const [{ n }] = await statement.execute({ n: 1 });
      statement.close();
      await connection.end();
      return n;
    },
    // Ended before they are answered, or never open: nobody hears of them.
    "POST /dropped": async () => {
      const connection = await mariadb.createConnection(options);
      for (const sql of ["SELECT SLEEP(0.2)", "SELECT 1"]) connection.query(sql).catch(() => {});
      await connection.end();
      const never = callbacks.createConnection({ ...options, port: 1 });
      never.on("error", () => {});
      never.query("SELECT 2", () => {});
      never.connect(() => {});
      return "dropped";
    },
    "POST /destroyed": async () => {
      const connection = await mariadb.createConnection(options);
      const slept = connection.query("SELECT SLEEP(20)").then(() => "slept", () => "gone");
      connection.destroy();
      return slept;
    },
    "POST /import": async ({ file }) => {
      writeFileSync(file, "INSERT INTO orders (item) VALUES ('imported');\n");
      const connection = await mariadb.createConnection(options);
      const imported = connection.importFile({ file });
      await Promise.all([imported, connection.query("INSERT INTO orders (item) VALUES ('after')")]);
      await connection.end();
    },
    "POST /refused": async () => mariadb.createConnection({ ...options, port: 1 }).catch((error) => error.code),
  },
});
