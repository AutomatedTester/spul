import { isAxiosError } from "axios";
import { type DestinationStream, type Logger, pino, stdSerializers } from "pino";

export function createLogger(level: string, to?: DestinationStream): Logger {
  return pino({ level, redact: ["req.headers.authorization"], serializers: { err: serializeError } }, to);
}

/** An Axios error carries its whole request: the carrier's key, and what the customer sent. */
function serializeError(error: Error): object {
  if (!isAxiosError(error)) return stdSerializers.err(error);
  return { type: error.name, message: error.message, code: error.code, status: error.response?.status, stack: error.stack };
}
