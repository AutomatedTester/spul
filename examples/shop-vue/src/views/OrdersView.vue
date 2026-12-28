<script setup lang="ts">
import { RouterLink } from 'vue-router'
import LoadError from '@/components/LoadError.vue'
import LoadingState from '@/components/LoadingState.vue'
import { useOrders } from '@/queries/orders'
import { formatDate, formatMoney } from '@/utils/format'

const { data: orders, error, refetch } = useOrders()
</script>

<template>
  <h1>Orders</h1>
  <LoadError v-if="error && !orders" :retry="refetch" />
  <LoadingState v-else-if="!orders" />
  <p v-else-if="orders.length === 0">You have not ordered anything yet.</p>
  <ul v-else>
    <li v-for="order in orders" :key="order.number">
      <RouterLink :to="{ name: 'order', params: { number: order.number } }"
        >Order {{ order.number }}</RouterLink
      >
      <time :datetime="order.placed_at">{{ formatDate(order.placed_at) }}</time>
      <span class="total">{{ formatMoney(order.total_cents) }}</span>
    </li>
  </ul>
</template>

<style scoped>
ul {
  margin: 0;
  padding: 0;
  list-style: none;
}

li {
  display: grid;
  grid-template-columns: 1fr 1fr auto;
  gap: 1rem;
  padding: 1rem 0;
  border-bottom: 1px solid var(--line);
}

time {
  color: var(--ink-soft);
}

.total {
  font-variant-numeric: tabular-nums;
}
</style>
