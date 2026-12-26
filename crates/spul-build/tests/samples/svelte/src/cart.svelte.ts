import { getContext, setContext } from "svelte";

class Cart {
  count = $state(0);
  add = () => {
    this.count += 1;
  };
}

export const provideCart = () => setContext("cart", new Cart());

export function useCart(): Cart {
  const cart = getContext<Cart | undefined>("cart");
  if (!cart) throw new Error("useCart needs provideCart above it");
  return cart;
}
