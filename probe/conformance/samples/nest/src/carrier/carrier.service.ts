import { HttpService } from '@nestjs/axios';
import { Injectable } from '@nestjs/common';
import { isAxiosError } from 'axios';
import { firstValueFrom, map, retry, throwError, timer } from 'rxjs';
import type { Return } from '../returns/entities/return.entity.js';

/** Books parcels with the carrier. */
@Injectable()
export class CarrierService {
  constructor(private readonly http: HttpService) {}

  /** The URL of a label for a return's parcel. The same return gets the same label. */
  bookLabel(booked: Return): Promise<string> {
    const reference = `return-${booked.id}`;
    const pieces = booked.items.reduce((sum, item) => sum + item.quantity, 0);
    const label = this.http
      // Asked again with the same key, the carrier gives the same label.
      .post<{ label_url?: string }>('/v1/labels', { reference, email: booked.email, pieces }, { headers: { 'idempotency-key': reference } })
      .pipe(
        retry({ count: 2, delay: (error, attempt) => (mayPass(error) ? timer(500 * 2 ** (attempt - 1)) : throwError(() => error)) }),
        map(({ data }) => {
          if (!data.label_url) throw new Error('the carrier answered without a label');
          return data.label_url;
        }),
      );
    return firstValueFrom(label);
  }
}

/** Whether a failure may be over the next time: no answer, or one that blames the carrier. */
function mayPass(error: unknown): boolean {
  return isAxiosError(error) && (error.response === undefined || error.response.status >= 500 || error.response.status === 429);
}
