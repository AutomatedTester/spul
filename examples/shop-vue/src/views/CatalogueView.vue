<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { RouterLink, useRoute, useRouter } from 'vue-router'
import LoadError from '@/components/LoadError.vue'
import LoadingState from '@/components/LoadingState.vue'
import ProductArt from '@/components/ProductArt.vue'
import { useProducts } from '@/queries/products'
import { formatMoney } from '@/utils/format'

const route = useRoute()
const router = useRouter()

/** What is searched for is in the address, so that it can be kept and shared. */
const search = computed(() => {
  const q = Array.isArray(route.query.q) ? route.query.q[0] : route.query.q
  return q?.trim() ?? ''
})
const typed = ref(search.value)
watch(search, (now) => (typed.value = now))

const { data: products, error, refetch } = useProducts(search)

function submit() {
  const q = typed.value.trim()
  router.push({ name: 'catalogue', query: q === '' ? {} : { q } })
}
</script>

<template>
  <div class="top">
    <h1>Catalogue</h1>
    <form role="search" @submit.prevent="submit">
      <input
        v-model="typed"
        type="search"
        aria-label="Search products"
        placeholder="Beans, mugs…"
      />
      <button type="submit">Search</button>
    </form>
  </div>

  <LoadError v-if="error && !products" :retry="refetch" />
  <LoadingState v-else-if="!products" :rows="4" />
  <p v-else-if="products.length === 0">No products match “{{ search }}”.</p>
  <ul v-else class="products" aria-label="Products">
    <li v-for="product in products" :key="product.sku">
      <ProductArt :slug="product.slug" />
      <h2>
        <RouterLink :to="{ name: 'product', params: { slug: product.slug } }">{{
          product.name
        }}</RouterLink>
      </h2>
      <p>{{ formatMoney(product.unit_cents) }}</p>
    </li>
  </ul>
</template>

<style scoped>
.top {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 1rem 2rem;
  margin-bottom: 2.5rem;
}

.top h1 {
  margin: 0;
}

form {
  display: flex;
  gap: 0.5rem;
}

.products {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(14rem, 1fr));
  gap: 2rem 1.5rem;
  margin: 0;
  padding: 0;
  list-style: none;
}

li {
  position: relative;
}

h2 {
  margin: 0.875rem 0 0.125rem;
  font-size: 1.125rem;
}

h2 a {
  color: inherit;
  text-decoration: none;
}

/* The whole tile is the link. */
h2 a::after {
  content: '';
  position: absolute;
  inset: 0;
}

li:hover a {
  text-decoration: underline;
}

p {
  margin: 0;
  color: var(--ink-soft);
}
</style>
