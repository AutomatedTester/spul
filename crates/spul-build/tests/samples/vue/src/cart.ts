import { inject, ref, type App, type InjectionKey, type Ref } from "vue";

const CART: InjectionKey<Ref<number>> = Symbol("cart");

export const cart = {
  install(app: App) {
    app.provide(CART, ref(0));
  },
};

export function useCart() {
  const count = inject(CART);
  if (!count) throw new Error("useCart needs the cart plugin");
  return { count, add: () => count.value++ };
}
