// Notes that are kept in SQLite, through the library that STORE names. It
// knows nothing of Spul.

import { createServer } from "node:http";
import { stores } from "./stores.mjs";

const store = await stores[process.env.STORE](process.env.DATABASE_URL);
await store.script(`
  CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, text TEXT NOT NULL, at TEXT DEFAULT CURRENT_TIMESTAMP);
  CREATE TABLE IF NOT EXISTS log (note INTEGER, at INTEGER);
  CREATE TRIGGER IF NOT EXISTS logged AFTER INSERT ON notes BEGIN
    INSERT INTO log VALUES (new.id, unixepoch('now'));
  END;
`);

const routes = {
  "POST /notes": async ({ text }) => {
    await store.run("INSERT INTO notes (text)\n  VALUES (?)", text);
    return store.all("SELECT n.text, n.at, l.at AS logged FROM notes n JOIN log l ON l.note = n.id");
  },
  "POST /times": async () =>
    store.all(`SELECT datetime('now') AS now, CURRENT_TIMESTAMP AS stamp, CURRENT_DATE AS day, CURRENT_TIME AS time,
      date('NOW', '+1 day') AS tomorrow, strftime('%s', 'now') AS seconds, typeof(unixepoch()) AS kind,
      unixepoch('now', 'subsec') AS ms, datetime(86400, 'unixepoch') AS given, datetime(NULL) AS none`),
  "POST /some": async ({ count }) => {
    const rows = await store.some("SELECT value FROM json_each('[1, 2, 3]')", count);
    return rows.map((row) => row.value);
  },
  "POST /together": async () => {
    store.together(() => {
      store.run("INSERT INTO notes (text) VALUES ('a'), ('b')");
      store.run("UPDATE notes SET text = 'c'");
    });
    return store.all("SELECT count(*) AS notes FROM notes");
  },
  "POST /wrong": async () => {
    try {
      return await store.all("SELECT nope FROM notes");
    } catch (error) {
      return error.message;
    }
  },
  "POST /each": async () => {
    await store.twice("INSERT INTO notes (text) VALUES (?)", "a", "b");
    return store.each("SELECT text FROM notes ORDER BY id");
  },
  // It fails some ms after its first row.
  "POST /each-wrong": async () => {
    const count = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100000) SELECT count(*) FROM n";
    return store.each(`SELECT json(text) FROM (SELECT '1' AS text UNION ALL SELECT substr('{', 1, (${count})))`);
  },
  "POST /closed": async () => store.closed("SELECT 1"),
  "POST /another": async () => {
    const other = store.another();
    const rows = other.prepare("SELECT text, at FROM notes").all().map((row) => ({ ...row }));
    other.close();
    return rows;
  },
  "POST /reopen": async () => {
    store.reopen();
    return store.all("SELECT datetime('now') AS now");
  },
  "POST /subsec": async () => store.all("SELECT unixepoch('subsec') AS seconds, datetime('SUBSECOND', '+1 day') AS tomorrow, date(' now') AS none"),
  "POST /large": async () => store.all("SELECT date(9223372036854775807) AS none"),
  "POST /null": async () => store.one("SELECT NULL"),
  "POST /commented": async () => {
    await store.run("-- why\n/* and * how */ INSERT INTO notes (text) VALUES ('a')");
    return null;
  },
  "POST /nested": async () => {
    store.define("notes_now", () => store.one("SELECT count(*) FROM notes"));
    return store.all("SELECT notes_now() AS notes");
  },
  "POST /unheard": async () => store.unheard("SELECT nope FROM notes"),
  "POST /strict": async () => {
    await store.script("PRAGMA foreign_keys = ON; DROP TABLE IF EXISTS gone; PRAGMA trusted_schema = OFF");
    await store.run("INSERT INTO notes (text) VALUES ('strict')");
    return store.all("SELECT at FROM notes WHERE text = 'strict'");
  },
};

createServer(async (request, response) => {
  let body = "";
  for await (const chunk of request) body += chunk;
  try {
    const answer = await routes[`${request.method} ${request.url}`](JSON.parse(body || "{}"));
    response.end(JSON.stringify(answer));
  } catch (error) {
    response.statusCode = 500;
    response.end(JSON.stringify(String(error)));
  }
}).listen(Number(process.env.PORT), "127.0.0.1", function () {
  console.log(`listening ${this.address().port}`);
});
