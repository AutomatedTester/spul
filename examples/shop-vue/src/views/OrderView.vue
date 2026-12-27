<script setup lang="ts">
import { computed, watchEffect } from 'vue'
import { isRefusal } from '@/api/client'
import LoadError from '@/components/LoadError.vue'
import LoadingState from '@/components/LoadingState.vue'
import OrderSummary from '@/components/OrderSummary.vue'
import { useOrder } from '@/queries/orders'
import { useBasketStore } from '@/stores/basket'
import { formatDate, formatMoney } from '@/utils/format'
import NotFoundView from './NotFoundView.vue'

const props = defineProps<{ number: string }>()

const { data: order, error, refetch } = useOrder(() => props.number)
const isUnknown = computed(() => isRefusal(error.value, 'unknown_order'))
const isNew = useBasketStore().takeConfirmation(Number(props.number))

watchEffect(() => {
  if (order.value) document.title = `Order ${order.value.number} · Fieldcup Coffee`
})
</script>

<template>
  <NotFoundView v-if="isUnknown" />
  <LoadError v-else-if="error && !order" :retry="refetch" />
  <LoadingState v-else-if="!order" />
  <template v-else>
    <h1>Order {{ order.number }}</h1>
    <div v-if="isNew" class="notice notice-good" role="status">
      <p>Thank you. Your order is confirmed.</p>
    </div>
    <div class="split">
      <div>
        <p>Placed on {{ formatDate(order.placed_at) }}.</p>
        <ul aria-label="Items">
          <li v-for="line in order.lines" :key="line.sku">
            <span>{{ line.name }}</span>
            <span class="each">{{ line.quantity }} × {{ formatMoney(line.unit_cents) }}</span>
            <span>{{ formatMoney(line.line_cents) }}</span>
          </li>
        </ul>
        <template v-if="order.delivery">
          <h2>Delivery</h2>
          <address>
            {{ order.delivery.name }}<br />
            {{ order.delivery.address }}<br />
            {{ order.delivery.town }}<br />
            {{ order.delivery.postcode }}
          </address>
        </template>
      </div>
      <aside class="panel" aria-label="Payment">
        <OrderSummary :quote="order" />
        <p>
          Paid {{ formatMoney(order.total_cents) }} with {{ order.card.brand }} ending
          {{ order.card.last4 }}.
        </p>
        <p v-if="order.email.status === 'sent'">A receipt was sent to {{ order.email.to }}.</p>
        <p v-else>A receipt is on its way to {{ order.email.to }}.</p>
      </aside>
    </div>
  </template>
</template>

<style scoped>
ul {
  margin: 1.5rem 0;
  padding: 0;
  list-style: none;
}

li {
  display: grid;
  grid-template-columns: 1fr auto 5rem;
  gap: 1rem;
  padding: 0.875rem 0;
  border-bottom: 1px solid var(--line);
  font-variant-numeric: tabular-nums;
}

li span:last-child {
  text-align: right;
}

.each {
  color: var(--ink-soft);
}

address {
  font-style: normal;
}
</style>
