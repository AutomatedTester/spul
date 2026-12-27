import { inject, InjectionToken, signal, type Provider, type WritableSignal } from "@angular/core";

const CART = new InjectionToken<WritableSignal<number>>("cart");

export function provideCart(): Provider {
  return { provide: CART, useFactory: () => signal(0) };
}

export function useCart() {
  const count = inject(CART, { optional: true });
  if (!count) throw new Error("useCart needs the cart's provider");
  return { count, add: () => count.update((n) => n + 1) };
}
