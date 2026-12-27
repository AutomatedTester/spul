<script setup lang="ts">
import { useCart } from "@/cart";
import { money } from "@/money";

defineProps<{ name: string; pence: number }>();
const { count, add } = useCart();
const shop = __SHOP__;
</script>

<template>
  <article :aria-label="name">
    <img src="/logo.svg" :alt="shop" />
    <p class="price">{{ money(pence) }}</p>
    <p role="status">{{ count }} in your basket</p>
    <button @click="add">Add to basket</button>
  </article>
</template>

<style scoped>
.price {
  color: var(--gone);
}
</style>
