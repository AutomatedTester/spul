import type { ErrorRequestHandler, RequestHandler } from "express";
import { ZodError, z } from "zod";

/** An error the client is told of. */
export class HttpError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export const notFound: RequestHandler = (req) => {
  throw new HttpError(404, "not_found", `Nothing is at ${req.path}.`);
};

export const errorHandler: ErrorRequestHandler = (error, req, res, next) => {
  if (res.headersSent) return next(error);
  if (error instanceof ZodError) {
    res.status(400).json({ error: { code: "invalid", message: "The request is not valid.", fields: z.flattenError(error).fieldErrors } });
    return;
  }
  // Express and its body parser say what went wrong with `status`.
  const status: number = error.status ?? 500;
  if (status >= 500) req.log.error(error);
  const code = error instanceof HttpError ? error.code : status >= 500 ? "internal" : "bad_request";
  const message: string = status >= 500 && !(error instanceof HttpError) ? "Something went wrong." : error.message;
  res.status(status).json({ error: { code, message } });
};
