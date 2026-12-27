import type { Return } from '../entities/return.entity.js';

/** A return, as the API gives it. */
export class ReturnDto {
  id: number;
  order: number;
  email: string;
  reason: string;
  status: string;
  label_url: string | null;
  items: { sku: string; quantity: number }[];
  created_at: Date;
  received_at: Date | null;

  static from(entity: Return): ReturnDto {
    const { id, order, email, reason, status, labelUrl, createdAt, receivedAt } = entity;
    const items = entity.items.map(({ sku, quantity }) => ({ sku, quantity }));
    return Object.assign(new ReturnDto(), { id, order, email, reason, status, label_url: labelUrl, items, created_at: createdAt, received_at: receivedAt });
  }
}
