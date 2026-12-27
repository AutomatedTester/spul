import { HttpClient, HttpErrorResponse, httpResource } from '@angular/common/http';
import { computed, DOCUMENT, effect, inject, Service, signal } from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { filter, firstValueFrom, fromEvent, merge, Observable } from 'rxjs';
import { Quote } from '../shared/order-summary';
import { isRefusal, Refusal, refusalOf } from '../shared/refusal';

/** The most of one product a basket holds. */
export const MAX_QUANTITY = 99;

export interface Cart {
  id: number;
  code: string | null;
  /** Why the cart's code takes nothing off, when it does not apply any more. */
  code_refused: Refusal | null;
  quote: Quote;
}

export interface Delivery {
  name: string;
  address: string;
  town: string;
  postcode: string;
}

interface CartReply {
  cart: Cart;
}

const KEY = 'larkrise.basket';

/** What the browser keeps, for every tab: which cart it is, or the order the last one became. */
interface Kept {
  cart: string | null;
  order?: number;
  /** Different after each change, so that the other tabs hear of it. */
  change: string;
}

/** The basket is not what the page showed when Pay was pressed. */
export class BasketChanged extends Error {}

/**
 * This browser's basket. The API keeps what is in it. The browser keeps which
 * cart it is, from the first thing added until it is paid for.
 */
@Service()
export class Basket {
  private readonly http = inject(HttpClient);
  private readonly document = inject(DOCUMENT);
  private readonly window = this.document.defaultView!;

  private kept = this.read();
  private readonly id = signal(this.kept.cart);
  private readonly loaded = httpResource(() => (this.id() ? urlOf(this.id()!) : undefined), {
    parse: (body) => (body as CartReply).cart,
  });

  /** The cart: `null` when there is none, and `undefined` until it is known. */
  readonly cart = computed(() => {
    if (this.id() === null) return null;
    return this.loaded.hasValue() ? this.loaded.value() : undefined;
  });
  readonly lines = computed(() => this.cart()?.quote.lines ?? []);
  readonly count = computed(() => this.lines().reduce((sum, line) => sum + line.quantity, 0));
  readonly error = computed(() => (this.id() === null ? undefined : this.loaded.error()));
  readonly isLoading = this.loaded.isLoading;

  /** The order that this basket became in another tab, or by a payment whose answer was lost. */
  readonly paidElsewhere = signal<number | null>(null);

  constructor() {
    // Another tab changed the basket, or may have while this one was put aside.
    merge(
      fromEvent<StorageEvent>(this.window, 'storage').pipe(filter(({ key }) => key === KEY)),
      fromEvent(this.document, 'visibilitychange').pipe(filter(() => !this.document.hidden)),
    )
      .pipe(takeUntilDestroyed())
      .subscribe(() => {
        this.catchUp();
        void this.inTurn(() => this.refresh());
      });
    // The API does not have it any more.
    effect(() => {
      if (refusalOf(this.loaded.error(), 'unknown_cart')) this.forget(this.id());
    });
  }

  /** Loads the basket again, for a page that is opened or that could not load it. */
  reload(): void {
    this.loaded.reload();
  }

  add(sku: string, quantity: number): Promise<void> {
    const body = { sku, quantity };
    const addTo = (id: string) =>
      this.take(id, this.http.post<CartReply>(`${urlOf(id)}/items`, body));
    return this.inTurn(async () => {
      const id = this.id();
      if (id !== null) {
        try {
          return await addTo(id);
        } catch (error) {
          if (!refusalOf(error, 'unknown_cart', 'cart_closed')) throw error;
          this.forget(id);
        }
      }
      const { cart } = await firstValueFrom(this.http.post<CartReply>('/api/carts', null));
      // Another tab may have started a basket meanwhile. Then this goes in that one.
      this.catchUp();
      if (this.id() === null) this.start(String(cart.id));
      await addTo(this.id()!);
    });
  }

  /** Changes a line by so many, from what it holds by then, so that quick taps add up. */
  changeBy(sku: string, by: number): Promise<void> {
    return this.change((url, { quote }) => {
      const line = quote.lines.find((line) => line.sku === sku);
      const quantity = Math.min(Math.max((line?.quantity ?? 0) + by, 0), MAX_QUANTITY);
      return this.http.put<CartReply>(`${url}/items/${encodeURIComponent(sku)}`, { quantity });
    });
  }

  remove(sku: string): Promise<void> {
    return this.changeBy(sku, -MAX_QUANTITY);
  }

  applyCode(code: string): Promise<void> {
    return this.change((url) => this.http.put<CartReply>(`${url}/code`, { code }));
  }

  removeCode(): Promise<void> {
    return this.change((url) => this.http.delete<CartReply>(`${url}/code`));
  }

  /**
   * Pays `total` for the basket, and gives its order's number. Throws
   * `BasketChanged`, and pays nothing, when it comes to something else by now.
   * The basket stays until `forget`, for the page that paid to be left first.
   */
  checkOut(
    card: number,
    delivery: Delivery,
    total: number,
  ): Promise<{ order: number; forget: () => void }> {
    return this.inTurn(async () => {
      const id = this.id();
      if (id === null) throw new BasketChanged();
      const cart = await this.fetch(id);
      if (cart.quote.total_cents !== total) throw new BasketChanged();
      try {
        const url = `${urlOf(id)}/checkout`;
        const reply = this.http.post<{ order: { number: number } }>(url, { card, delivery });
        const { order } = await firstValueFrom(reply);
        return { order: order.number, forget: () => this.forget(id, order.number) };
      } catch (error) {
        // Paid for already, by a payment whose answer was lost or in another tab.
        const paid = refusalOf(error, 'cart_closed')?.order;
        if (paid === undefined) throw error;
        return { order: paid, forget: () => this.forget(id, paid) };
      }
    });
  }

  private change(request: (url: string, cart: Cart) => Observable<CartReply>): Promise<void> {
    return this.inTurn(async () => {
      const id = this.id();
      if (id === null) return;
      try {
        const cart = this.cart() ?? (await this.fetch(id));
        await this.take(id, request(urlOf(id), cart));
      } catch (error) {
        const over = refusalOf(error, 'unknown_cart', 'cart_closed');
        if (!over) throw error;
        this.forget(id, over.order);
        this.paidElsewhere.set(over.order ?? null);
      }
    });
  }

  /** Shows the cart a change left, and tells the other tabs. */
  private async take(id: string, reply: Observable<CartReply>): Promise<void> {
    const { cart } = await firstValueFrom(reply);
    if (this.id() !== id) return;
    this.loaded.set(cart);
    this.keep({ cart: id });
  }

  private async fetch(id: string): Promise<Cart> {
    const { cart } = await firstValueFrom(this.http.get<CartReply>(urlOf(id)));
    if (this.id() === id) this.loaded.set(cart);
    return cart;
  }

  /** Asks the API for the cart, and leaves the page as it is when that fails. */
  private async refresh(): Promise<void> {
    const id = this.id();
    if (id === null) return;
    try {
      await this.fetch(id);
    } catch (error) {
      if (refusalOf(error, 'unknown_cart')) this.forget(id);
    }
  }

  /** One change at a time, each from where the last one left the basket. */
  private inTurn<T>(change: () => Promise<T>): Promise<T> {
    const turn = this.last.then(async () => {
      this.catchUp();
      try {
        return await change();
      } catch (error) {
        // An answer that was lost may have been to a change that was made.
        if (error instanceof HttpErrorResponse && !isRefusal(error)) await this.refresh();
        throw error;
      }
    });
    this.last = turn.catch(() => undefined);
    return turn;
  }
  private last: Promise<unknown> = Promise.resolve();

  private start(id: string): void {
    this.keep({ cart: id });
    this.paidElsewhere.set(null);
    this.id.set(id);
  }

  /** Lets go of a cart, and of nothing else that has taken its place. */
  private forget(id: string | null, order?: number): void {
    this.catchUp();
    if (id === null || this.id() !== id) return;
    this.keep({ cart: null, order });
    this.id.set(null);
  }

  /** Follows what another tab has kept since this one last looked. */
  private catchUp(): void {
    const now = this.read();
    if (now.change === this.kept.change) return;
    this.kept = now;
    if (now.cart === this.id()) return;
    this.paidElsewhere.set(now.order ?? null);
    this.id.set(now.cart);
  }

  // A browser that blocks a site's storage throws. The basket then lasts as long as the page.
  private read(): Kept {
    const before = this.kept ?? { cart: null, change: '' };
    try {
      return JSON.parse(this.window.localStorage.getItem(KEY) ?? 'null') ?? before;
    } catch {
      return before;
    }
  }

  private keep(what: Omit<Kept, 'change'>): void {
    this.kept = { ...what, change: `${Date.now()}-${Math.random()}` };
    try {
      this.window.localStorage.setItem(KEY, JSON.stringify(this.kept));
    } catch {
      // See `read`.
    }
  }
}

function urlOf(id: string): string {
  return `/api/carts/${encodeURIComponent(id)}`;
}
