import express, { type Express } from "express";
import helmet from "helmet";
import type { Logger } from "pino";
import { pinoHttp } from "pino-http";
import type { Carrier } from "./carrier.ts";
import { errorHandler, notFound } from "./errors.ts";
import type { Returns } from "./returns/repository.ts";
import { returnsRouter } from "./returns/routes.ts";

export interface Dependencies {
  returns: Returns;
  carrier: Carrier;
  logger: Logger;
  /** Whether the service can answer. */
  healthy: () => Promise<unknown>;
}

export function createApp({ returns, carrier, logger, healthy }: Dependencies): Express {
  const app = express();
  app.use(helmet());
  app.use(pinoHttp({ logger, autoLogging: { ignore: (req) => req.url === "/healthz" } }));
  app.use(express.json({ limit: "100kb" }));

  app.get("/healthz", async (_req, res) => {
    await healthy();
    res.json({ status: "ok" });
  });
  app.use("/returns", returnsRouter(returns, carrier));

  app.use(notFound);
  app.use(errorHandler);
  return app;
}
