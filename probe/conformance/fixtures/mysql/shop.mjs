// A small shop on MySQL or MariaDB, whatever its driver. `db` has:
// - `query(sql, values)` and `execute(sql, values)`, which answer with the
//   rows, or with what changed;
// - `one(work)`, which gives `work` one connection, with the same two;
// - of that connection also `reset()` and `changeUser()`;
// - `routes`, what only this driver does.

import { createServer } from "node:http";

export async function serve(db) {
  const now = "SELECT DATE_FORMAT(NOW(3), '%Y-%m-%d %H:%i:%s.%f') AS now";
  const routes = {
    "POST /orders": async ({ item, card }) => {
      const { affectedRows } = await db.query("INSERT INTO  orders (item, card)\n  VALUES (?, ?)", [item, card]);
      const rows = await db.execute("SELECT item FROM orders WHERE item = ? AND 'a  b' <> \"c  \\\"  d\"", [item]);
      return { affectedRows: Number(affectedRows), rows };
    },
    "POST /none": async () => (await db.query("UPDATE orders SET item = 'x' WHERE item = 'nobody'")).affectedRows,
    "POST /wrong": async () => db.query("SELECT * FROM nowhere").catch(() => db.execute("SELECT * FROM nobody").catch((error) => error.code)),
    "POST /now": async () => {
      const [{ now: queried }] = await db.query(now);
      const [{ now: executed }] = await db.execute(now);
      await db.query("INSERT INTO orders (item) VALUES ('clock')");
      const [{ at }] = await db.query("SELECT DATE_FORMAT(MAX(at), '%Y-%m-%d %H:%i:%s.%f') AS at FROM orders");
      return [queried, executed, at];
    },
    // A statement that asks about the one before it.
    "POST /counted": async () =>
      db.one(async (one) => {
        await one.query("INSERT INTO orders (item) VALUES ('a'), ('b'), ('c')");
        return Number((await one.query("SELECT ROW_COUNT() AS n"))[0].n);
      }),
    // A job that starts later, in the same connection.
    "POST /later": async ({ ms }) => void setTimeout(async () => db.query("INSERT INTO orders (item) VALUES ('later')"), ms),
    "POST /ats": async () => db.query("SELECT item, DATE_FORMAT(at, '%Y-%m-%d %H:%i:%s.%f') AS at FROM orders ORDER BY id"),
    // More at once than the pool has connections.
    "POST /many": async ({ n }) => (await Promise.all(Array.from({ length: n }, (_, i) => db.query("SELECT ? AS i", [i])))).length,
    "POST /slow": async () => void (await db.query("SELECT SLEEP(0.3)")),
    "POST /database": async ({ to }) =>
      db.one(async (one) => {
        await one.query(`USE ${to}`);
        await one.query("SELECT 1");
        await one.query("USE shop_of_no_one").catch(() => {});
        await one.query("SELECT 2");
      }),
    // Asked for at once, behind the one that changes the database.
    "POST /behind": async () =>
      db.one(async (one) => {
        await Promise.all([one.query("USE information_schema"), one.query("SELECT 1")]);
      }),
    // A session that starts anew, and reads the time again.
    "POST /anew": async ({ how }) =>
      db.one(async (one) => {
        await one.query("SELECT 1");
        await one[how]();
        return (await one.query(now))[0].now;
      }),
    "POST /long": async ({ length }) => (await db.query(`SELECT LENGTH('${"a".repeat(length)}') AS n`))[0].n,
    // The server ends the connection under the statement.
    "POST /killed": async () =>
      db.one(async (one) => {
        const [{ id }] = await one.query("SELECT CONNECTION_ID() AS id");
        const slept = one.query("SELECT SLEEP(20)").then(() => "slept", () => "gone");
        await db.query(`KILL ${id}`);
        return slept;
      }),
    ...db.routes,
  };
  const server = createServer(async (req, res) => {
    let body = "";
    for await (const chunk of req) body += chunk;
    res.setHeader("content-type", "application/json");
    const text = (it) => JSON.stringify(it ?? null, (_, value) => (typeof value === "bigint" ? Number(value) : value));
    try {
      res.end(text(await routes[`${req.method} ${req.url}`](JSON.parse(body))));
    } catch (error) {
      console.error(error);
      res.statusCode = 500;
      res.end(text({ error: error.message }));
    }
  });
  server.listen(Number(process.env.PORT), "127.0.0.1", () => console.log(`listening ${server.address().port}`));
}
