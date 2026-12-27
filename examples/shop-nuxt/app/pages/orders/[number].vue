<script setup lang="ts">
const route = useRoute()
const { data: order, error, refresh } = await useFetch(() => `/api/orders/${encodeURIComponent(String(route.params.number))}` as '/api/orders/:number')
if (error.value?.statusCode === 404) {
  throw createError({ statusCode: 404, message: 'No such order', fatal: true })
}
useHead({ title: () => `Order ${route.params.number}` })

// Said until this page is left, and never again.
const justPlaced = useJustPlaced()
const isNew = computed(() => order.value?.number === justPlaced.value)
onUnmounted(() => (justPlaced.value = undefined))
</script>

<template>
  <LoadError
    v-if="!order"
    @retry="refresh()"
  />
  <div v-else>
    <PageTitle>Order {{ order.number }}</PageTitle>
    <UAlert
      v-if="isNew"
      role="status"
      color="success"
      variant="subtle"
      icon="i-lucide-party-popper"
      class="mb-8"
      title="Thank you. Your order is confirmed."
    />
    <div class="grid items-start gap-10 lg:grid-cols-[1fr_22rem]">
      <div class="space-y-8">
        <p>Placed on {{ formatDate(order.placedAt) }}.</p>
        <ul
          aria-label="Items"
          class="divide-y divide-default border-y border-default"
        >
          <li
            v-for="line in order.lines"
            :key="line.sku"
            class="flex gap-6 py-3 tabular-nums"
          >
            <span class="grow">{{ line.name }}</span>
            <span class="text-muted">{{ line.quantity }} × {{ formatMoney(line.unitCents) }}</span>
            <span class="w-20 text-right">{{ formatMoney(line.quantity * line.unitCents) }}</span>
          </li>
        </ul>
        <section>
          <h2 class="mb-2 font-bold">
            Delivery
          </h2>
          <address class="not-italic">
            <div>{{ order.delivery.name }}</div>
            <div>{{ order.delivery.address }}</div>
            <div>{{ order.delivery.town }}</div>
            <div>{{ order.delivery.postcode }}</div>
          </address>
        </section>
      </div>
      <UCard :ui="{ body: 'space-y-4' }">
        <OrderSummary :totals="order" />
        <p>
          Paid {{ formatMoney(order.totalCents) }} with {{ order.card.brand }} ending {{ order.card.last4 }}.
        </p>
        <p>
          {{ order.receiptSent
            ? `A receipt was sent to ${order.email}.`
            : `A receipt is on its way to ${order.email}.` }}
        </p>
      </UCard>
    </div>
  </div>
</template>
