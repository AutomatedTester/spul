import {
  HttpBackend,
  HttpErrorResponse,
  HttpEvent,
  HttpRequest,
  HttpResponse,
} from '@angular/common/http';
import { defer, delay, from, Observable, of, switchMap, throwError } from 'rxjs';
import { Product } from '../app/catalogue/product';
import { Delivery } from '../app/basket/basket';
import { Order } from '../app/orders/order';
import { Quote } from '../app/shared/order-summary';

export const PRODUCTS: Product[] = [
  {
    sku: 'BEANS-250',
    slug: 'house-blend-beans',
    name: 'House blend beans, 250 g',
    description: 'Chocolate and hazelnut, roasted in small batches every Tuesday.',
    unit_cents: 850,
  },
  {
    sku: 'MUG',
    slug: 'enamel-mug',
    name: 'Enamel mug',
    description: 'Holds 350 ml, survives a campfire, and chips with character.',
    unit_cents: 1200,
  },
];

const CARDS = [
  { id: 1, brand: 'Visa', last4: '4242', expiry: '12/2030', expired: false },
  { id: 3, brand: 'Visa', last4: '0005', expiry: '11/2025', expired: true },
];

const CODES: Record<string, { percent: number; from: number }> = {
  WELCOME10: { percent: 10, from: 0 },
  BULK: { percent: 5, from: 5000 },
};

interface StoredCart {
  items: Map<string, number>;
  code: string | null;
  order?: number;
}

type Body = Record<string, unknown>;
type Answer = [status: number, body: unknown];

/**
 * The checkout's API, in memory: what the shop's pages are tested in front of.
 * It answers as `examples/checkout` does.
 */
export class FakeApi implements HttpBackend {
  readonly carts = new Map<string, StoredCart>();
  readonly orders: Order[] = [];
  /** What was asked for, as `POST /api/carts`. */
  readonly asked: string[] = [];

  private readonly held = new Map<string, Promise<void>>();
  private readonly down = new Set<string>();
  private readonly lost = new Set<string>();
  private readonly refusals = new Map<string, Answer>();

  /** Keeps every answer to `what`, such as `GET /api/cards`, until the function it gives is called. */
  hold(what: string): () => void {
    const { promise, resolve } = Promise.withResolvers<void>();
    this.held.set(what, promise);
    return () => {
      this.held.delete(what);
      resolve();
    };
  }

  /** Has `what` fail as it does when nothing answers, until `restore`. */
  cut(what: string): void {
    this.down.add(what);
  }

  restore(): void {
    this.down.clear();
  }

  /** Does `what` once, and has its answer never arrive. */
  loseAnswer(what: string): void {
    this.lost.add(what);
  }

  /** Answers `what` this way once. */
  refuse(what: string, status: number, body: unknown): void {
    this.refusals.set(what, [status, body]);
  }

  /** Pays for a cart from somewhere other than the page. */
  payElsewhere(id: string): number {
    const delivery = { name: 'Sam', address: '1 Side', town: 'Leith', postcode: 'EH6 6AA' };
    const [, body] = this.checkOut(this.carts.get(id)!, { card: 1, delivery });
    return (body as { order: Order }).order.number;
  }

  handle(request: HttpRequest<unknown>): Observable<HttpEvent<unknown>> {
    const what = `${request.method} ${request.url}`;
    return defer(() => {
      this.asked.push(what);
      return from(this.held.get(what) ?? Promise.resolve());
    }).pipe(
      delay(0),
      switchMap(() => {
        if (this.down.has(what)) {
          return throwError(() => new HttpErrorResponse({ status: 0, url: request.url }));
        }
        const refusal = this.refusals.get(what);
        this.refusals.delete(what);
        const [status, given] = refusal ?? this.answer(request);
        if (this.lost.delete(what)) {
          return throwError(() => new HttpErrorResponse({ status: 504, url: request.url }));
        }
        const body = structuredClone(given);
        return status < 400
          ? of(new HttpResponse({ status, body, url: request.url }))
          : throwError(() => new HttpErrorResponse({ status, error: body, url: request.url }));
      }),
    );
  }

  private answer(request: HttpRequest<unknown>): Answer {
    const [area, key, part, sku] = request.url
      .replace(/^\/api\//, '')
      .split('/')
      .map(decodeURIComponent);
    const body = (request.body ?? {}) as Body;
    switch (`${request.method} ${area}`) {
      case 'GET products':
        return key ? this.product(key) : this.search(request.params.get('q') ?? '');
      case 'GET cards':
        return [200, { cards: CARDS }];
      case 'GET orders': {
        if (!key) return [200, { orders: this.orders.toReversed() }];
        const order = this.orders.find((order) => String(order.number) === key);
        return order ? [200, { order }] : [404, { error: 'unknown_order' }];
      }
    }
    if (area !== 'carts') return [404, { error: 'not_found' }];
    if (!key) {
      const id = String(this.carts.size + 1);
      this.carts.set(id, { items: new Map(), code: null });
      return [201, this.view(id)];
    }
    const cart = this.carts.get(key);
    if (!cart) return [404, { error: 'unknown_cart' }];
    if (request.method === 'GET') return [200, this.view(key)];
    if (cart.order) return [409, { error: 'cart_closed', order: cart.order }];
    switch (`${request.method} ${part}`) {
      case 'POST items':
        return this.put(key, String(body['sku']), Number(body['quantity']), true);
      case 'PUT items':
        return this.put(key, sku, Number(body['quantity']), false);
      case 'PUT code':
        return this.setCode(key, String(body['code']));
      case 'DELETE code':
        cart.code = null;
        return [200, this.view(key)];
      case 'POST checkout':
        return this.checkOut(cart, body);
    }
    return [404, { error: 'not_found' }];
  }

  private product(slug: string): Answer {
    const product = PRODUCTS.find((product) => product.slug === slug);
    return product ? [200, { product }] : [404, { error: 'unknown_product' }];
  }

  private search(q: string): Answer {
    const words = q.toLowerCase().split(/\s+/);
    const products = PRODUCTS.filter(({ name, description }) =>
      words.every((word) => `${name} ${description}`.toLowerCase().includes(word)),
    );
    return [200, { products }];
  }

  private put(id: string, sku: string, quantity: number, adds: boolean): Answer {
    const { items } = this.carts.get(id)!;
    const wanted = quantity + (adds ? (items.get(sku) ?? 0) : 0);
    if (wanted > 99) return [422, { error: 'bad_quantity' }];
    if (wanted === 0) items.delete(sku);
    else items.set(sku, wanted);
    return [200, this.view(id)];
  }

  private setCode(id: string, given: string): Answer {
    const code = given.toUpperCase();
    const rule = CODES[code];
    if (!rule) return [422, { error: 'unknown_code', code }];
    const cart = this.carts.get(id)!;
    if (quote(cart.items, null).subtotal_cents < rule.from) return [422, needsMore(code)];
    cart.code = code;
    return [200, this.view(id)];
  }

  private checkOut(cart: StoredCart, body: Body): Answer {
    const card = CARDS.find((card) => card.id === body['card']);
    if (cart.items.size === 0) return [409, { error: 'cart_empty' }];
    if (!card) return [422, { error: 'unknown_card' }];
    if (card.expired) return [402, { error: 'card_expired', card }];
    const order: Order = {
      ...quote(cart.items, cart.code),
      number: 1001 + this.orders.length,
      placed_at: '2026-01-01T23:30:00.000Z',
      card: { brand: card.brand, last4: card.last4 },
      email: { to: 'sam@example.com', status: 'queued' },
      delivery: body['delivery'] as Delivery,
    };
    this.orders.push(order);
    cart.order = order.number;
    return [201, { order }];
  }

  private view(id: string) {
    const { items, code } = this.carts.get(id)!;
    const refused = code !== null && quote(items, null).subtotal_cents < CODES[code].from;
    return {
      cart: {
        id: Number(id),
        code,
        code_refused: refused ? needsMore(code) : null,
        quote: quote(items, refused ? null : code),
      },
    };
  }
}

function needsMore(code: string) {
  return { error: 'code_needs_more', code, min_subtotal_cents: CODES[code].from };
}

function quote(items: Map<string, number>, code: string | null): Quote {
  const lines = [...items].map(([sku, quantity]) => {
    const { name, unit_cents } = PRODUCTS.find((product) => product.sku === sku)!;
    return { sku, name, quantity, unit_cents, line_cents: quantity * unit_cents };
  });
  const subtotal_cents = lines.reduce((sum, line) => sum + line.line_cents, 0);
  const percent = code ? CODES[code].percent : 0;
  const cents = Math.round((subtotal_cents * percent) / 100);
  const tax_cents = Math.round((subtotal_cents - cents) / 5);
  return {
    lines,
    subtotal_cents,
    discount: code ? { code, percent, cents } : null,
    tax_cents,
    total_cents: subtotal_cents - cents + tax_cents,
  };
}
