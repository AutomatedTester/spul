import { createContext, useContext, useState, type ReactNode } from "react";

interface Cart {
  count: number;
  add(): void;
}

const CartContext = createContext<Cart | null>(null);

export function CartProvider({ children }: { children: ReactNode }) {
  const [count, setCount] = useState(0);
  return <CartContext value={{ count, add: () => setCount(count + 1) }}>{children}</CartContext>;
}

export function useCart(): Cart {
  const cart = useContext(CartContext);
  if (!cart) throw new Error("useCart needs a CartProvider around it");
  return cart;
}
