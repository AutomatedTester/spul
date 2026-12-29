import express, { type Express, type Router } from "express";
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
  /** Routes beside the API's own. */
  more?: Router;
}

export function createApp({ returns, carrier, logger, healthy, more }: Dependencies): Express {
  const app = express();
  app.use(helmet());
  app.use(pinoHttp({ logger, autoLogging: { ignore: (req) => req.url === "/healthz" } }));
  app.use(express.json({ limit: "100kb" }));

  app.get("/healthz", async (_req, res) => {
    await healthy();
    res.json({ status: "ok" });
  });
  app.use("/returns", returnsRouter(returns, carrier));

  if (more) app.use(more);

  app.use(notFound);
  app.use(errorHandler);
  return app;
}
