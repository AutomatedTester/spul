import type { ReactNode } from "react";
import { CartProvider } from "@/cart";

export default function Providers({ children }: { children: ReactNode }) {
  return <CartProvider>{children}</CartProvider>;
}
