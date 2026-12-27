import { Delivery } from '../basket/basket';
import { Quote } from '../shared/order-summary';

export interface PlacedOrder {
  number: number;
  placed_at: string;
  total_cents: number;
}

export interface Order extends Quote, PlacedOrder {
  card: { brand: string; last4: string };
  email: { to: string; status: 'queued' | 'sent' | 'failed' };
  delivery: Delivery | null;
}
