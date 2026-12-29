import { Pool } from "pg";
import { createApp } from "./app.ts";
import { ParcelsApi } from "./carrier.ts";
import { loadConfig } from "./config.ts";
import { createLogger } from "./logger.ts";
import { PostgresReturns } from "./returns/repository.ts";

const config = loadConfig();
const logger = createLogger(config.LOG_LEVEL);
const pool = new Pool({ connectionString: config.DATABASE_URL });
pool.on("error", (error) => logger.error(error, "a database connection failed"));

const app = createApp({
  returns: new PostgresReturns(pool),
  carrier: new ParcelsApi(config.CARRIER_URL, config.CARRIER_KEY),
  logger,
  healthy: () => pool.query("SELECT 1"),
});
const server = app.listen(config.PORT, (error) => {
  if (error) throw error;
  logger.info("listening on %d", config.PORT);
});

for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.once(signal, () => {
    server.close(() => void pool.end());
    server.closeIdleConnections();
  });
}
