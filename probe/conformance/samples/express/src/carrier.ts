import axios, { isAxiosError, type AxiosInstance } from "axios";
import pRetry from "p-retry";
import { z } from "zod";
import type { Return } from "./returns/schema.ts";

const Label = z.object({ label_url: z.url() });

/** Books parcels with the carrier. */
export interface Carrier {
  /** The URL of a label for a return's parcel. The same return gets the same label. */
  bookLabel(booked: Return): Promise<string>;
}

export class ParcelsApi implements Carrier {
  readonly #http: AxiosInstance;

  constructor(baseURL: string, key: string) {
    this.#http = axios.create({ baseURL, timeout: 5_000, headers: { authorization: `Bearer ${key}` } });
  }

  async bookLabel(booked: Return): Promise<string> {
    const reference = `return-${booked.id}`;
    const book = () =>
      this.#http.post<unknown>(
        "/v1/labels",
        { reference, email: booked.email, pieces: booked.items.reduce((sum, item) => sum + item.quantity, 0) },
        // Asked again with the same key, the carrier gives the same label.
        { headers: { "idempotency-key": reference } },
      );
    const { data } = await pRetry(book, { retries: 2, minTimeout: 500, shouldRetry: ({ error }) => mayPass(error) });
    return Label.parse(data).label_url;
  }
}

/** Whether a failure may be over the next time: no answer, or one that blames the carrier. */
function mayPass(error: unknown): boolean {
  return isAxiosError(error) && (error.response === undefined || error.response.status >= 500 || error.response.status === 429);
}
