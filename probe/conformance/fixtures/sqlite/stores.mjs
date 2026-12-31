// The one thing the shop's notes need of a library: to ask one statement
// (`all`), to change something (`run`), to run a script, to take rows until
// it has enough (`some`), and to do several things together.

export const stores = {
  async "better-sqlite3"(path) {
    const { default: Database } = await import("better-sqlite3");
    const db = new Database(path);
    db.pragma("journal_mode = WAL");
    return {
      all: (sql, ...values) => db.prepare(sql).all(...values),
      run: (sql, ...values) => db.prepare(sql).run(...values),
      script: (sql) => db.exec(sql),
      some: (sql, count) => take(db.prepare(sql).iterate(), count),
      together: (work) => db.transaction(work)(),
    };
  },
  async "node:sqlite"(path) {
    const { DatabaseSync } = await import("node:sqlite");
    const db = new DatabaseSync(path);
    db.exec("PRAGMA journal_mode = WAL");
    return {
      all: (sql, ...values) => db.prepare(sql).all(...values),
      run: (sql, ...values) => db.prepare(sql).run(...values),
      script: (sql) => db.exec(sql),
      some: (sql, count) => take(db.prepare(sql).iterate(), count),
      together(work) {
        db.exec("BEGIN");
        work();
        db.exec("COMMIT");
      },
    };
  },
  async "@libsql/client"(path) {
    const { createClient } = await import("@libsql/client");
    const db = createClient({ url: `file:${path.replaceAll("\\", "/")}` });
    const all = async (sql, ...args) => (await db.execute({ sql, args })).rows.map((row) => ({ ...row }));
    return { all, run: all, script: (sql) => db.executeMultiple(sql) };
  },
  async sqlite3(path) {
    const { default: sqlite3 } = await import("sqlite3");
    const db = await new Promise((resolve, reject) => {
      const opened = new sqlite3.Database(path, (error) => (error ? reject(error) : resolve(opened)));
    });
    const ask = (method) => (sql, ...values) =>
      new Promise((resolve, reject) => db[method](sql, ...values, (error, rows) => (error ? reject(error) : resolve(rows))));
    return {
      all: ask("all"),
      run: ask("run"),
      script: ask("exec"),
      each: (sql) =>
        new Promise((resolve, reject) => {
          const rows = [];
          db.each(sql, (_, row) => rows.push(row), (error) => (error ? reject(error) : resolve(rows)));
        }),
      /** Prepared once, and asked twice. */
      async twice(sql, ...values) {
        const statement = db.prepare(sql);
        for (const value of values) await new Promise((resolve) => statement.run(value, resolve));
        await new Promise((resolve) => statement.finalize(resolve));
      },
      /** Asked with nobody to tell of what goes wrong but who listens. */
      unheard: (sql) => new Promise((resolve) => db.prepare(sql).on("error", (error) => resolve(error.message)).run()),
    };
  },
};

function take(rows, count) {
  const taken = [];
  for (const row of rows) {
    taken.push(row);
    if (taken.length === count) break;
  }
  return taken;
}
