import mongoose from "mongoose";
import { createApp } from "./app.ts";
import { ParcelsApi } from "./carrier.ts";
import { loadConfig } from "./config.ts";
import { createLogger } from "./logger.ts";
import { MongoReturns } from "./returns/repository.ts";

const config = loadConfig();
const logger = createLogger(config.LOG_LEVEL);
mongoose.connection.on("error", (error) => logger.error(error, "the database connection failed"));
// A request fails in a few seconds when the database is away, not in half a minute.
await mongoose.connect(config.MONGODB_URI, { serverSelectionTimeoutMS: 5_000 });

const app = createApp({
  returns: new MongoReturns(),
  carrier: new ParcelsApi(config.CARRIER_URL, config.CARRIER_KEY),
  logger,
  healthy: () => mongoose.connection.db!.admin().ping(),
});
const server = app.listen(config.PORT, (error) => {
  if (error) throw error;
  logger.info("listening on %d", config.PORT);
});

for (const signal of ["SIGINT", "SIGTERM"] as const) {
  process.once(signal, () => {
    server.close(() => void mongoose.disconnect());
    server.closeIdleConnections();
  });
}
