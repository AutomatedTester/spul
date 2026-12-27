import { useCart } from "@/cart";
import { money } from "@/money";
import styles from "./ProductCard.module.css";

declare const __SHOP__: string;

export function ProductCard({ name, pence }: { name: string; pence: number }) {
  const cart = useCart();
  return (
    <article aria-label={name}>
      <img src={`${import.meta.env.BASE_URL}logo.svg`} alt={__SHOP__} />
      <p className={styles.price}>{money(pence)}</p>
      <p role="status">{`${cart.count} in your basket`}</p>
      <button onClick={cart.add}>Add to basket</button>
    </article>
  );
}
