<script lang="ts">
  import { useCart } from "./cart.svelte";
  import { money } from "./money";

  let { name, pence }: { name: string; pence: number } = $props();
  const cart = useCart();
  const shop = __SHOP__;
</script>

<article aria-label={name}>
  <img src="/logo.svg" alt={shop} />
  <p class="price">{money(pence)}</p>
  <p role="status">{`${cart.count} in your basket`}</p>
  <button onclick={cart.add}>Add to basket</button>
</article>

<style>
  .price {
    color: var(--gone);
  }
</style>
