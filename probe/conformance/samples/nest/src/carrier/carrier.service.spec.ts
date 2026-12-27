import { HttpService } from '@nestjs/axios';
import { AxiosError, type AxiosResponse } from 'axios';
import { defer } from 'rxjs';
import type { Return } from '../returns/entities/return.entity.js';
import { CarrierService } from './carrier.service.js';

const booked = { id: 7, email: 'sam@example.com', items: [{ sku: 'MUG', quantity: 2 }, { sku: 'TEE', quantity: 1 }] } as Return;
const failure = (status: number) => new AxiosError('refused', undefined, undefined, undefined, { status } as AxiosResponse);

describe('CarrierService', () => {
  const ask = vi.fn();
  const post = vi.fn((..._asked: unknown[]) => defer(async () => ({ data: await ask() })));
  const carrier = new CarrierService({ post } as unknown as HttpService);

  beforeEach(() => {
    ask.mockReset();
    post.mockClear();
  });

  it('books a label again when the carrier fails once, under one key', async () => {
    ask.mockRejectedValueOnce(failure(503)).mockResolvedValue({ label_url: 'https://labels.example/7.pdf' });
    await expect(carrier.bookLabel(booked)).resolves.toBe('https://labels.example/7.pdf');
    expect(ask).toHaveBeenCalledTimes(2);
    expect(post).toHaveBeenCalledWith(
      '/v1/labels',
      { reference: 'return-7', email: 'sam@example.com', pieces: 3 },
      { headers: { 'idempotency-key': 'return-7' } },
    );
  });

  it('does not ask again after a refusal, nor take an answer without a label', async () => {
    ask.mockRejectedValueOnce(failure(422)).mockResolvedValueOnce({});
    await expect(carrier.bookLabel(booked)).rejects.toThrow('refused');
    await expect(carrier.bookLabel(booked)).rejects.toThrow('without a label');
    expect(ask).toHaveBeenCalledTimes(2);
  });
});
