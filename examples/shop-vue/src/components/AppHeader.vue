<script setup lang="ts">
import { RouterLink, useRoute } from 'vue-router'
import { useBasket } from '@/queries/basket'

const route = useRoute()
const { count } = useBasket()
</script>

<template>
  <header class="header">
    <div class="inner">
      <p class="brand">Fieldcup <span>Coffee</span></p>
      <nav aria-label="Shop">
        <RouterLink :to="{ name: 'catalogue' }">Catalogue</RouterLink>
        <RouterLink :to="{ name: 'basket' }">
          Basket
          <span v-if="count > 0 && route.name !== 'basket'" class="count" aria-hidden="true">{{
            count
          }}</span>
        </RouterLink>
        <RouterLink :to="{ name: 'orders' }">Orders</RouterLink>
      </nav>
    </div>
  </header>
</template>

<style scoped>
.header {
  background: var(--forest);
  color: var(--cream);
}

.inner {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.5rem 2rem;
  width: min(100% - 2.5rem, 68rem);
  margin: 0 auto;
  padding: 1rem 0;
}

.brand {
  margin: 0;
  font-family: var(--serif);
  font-size: 1.375rem;
}

.brand span {
  font-style: italic;
  opacity: 0.75;
}

nav {
  display: flex;
  gap: 0.25rem;
}

nav a {
  padding: 0.5rem 0.875rem;
  border-radius: 999px;
  color: inherit;
  text-decoration: none;
}

nav a:hover {
  background: rgb(255 255 255 / 10%);
}

nav a.router-link-active {
  background: rgb(255 255 255 / 16%);
}

.count {
  display: inline-block;
  min-width: 1.375rem;
  margin-left: 0.25rem;
  padding: 0 0.375rem;
  border-radius: 999px;
  background: var(--clay);
  font-size: 0.8125rem;
  line-height: 1.375rem;
  text-align: center;
}
</style>
