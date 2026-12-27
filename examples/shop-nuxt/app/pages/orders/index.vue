<script setup lang="ts">
useHead({ title: 'Orders' })

const { data: orders, refresh } = await useFetch('/api/orders')
</script>

<template>
  <div>
    <PageTitle>Orders</PageTitle>
    <LoadError
      v-if="!orders"
      @retry="refresh()"
    />
    <p v-else-if="orders.length === 0">
      You have not ordered anything yet.
    </p>
    <ul
      v-else
      class="divide-y divide-default border-y border-default"
    >
      <li
        v-for="order in orders"
        :key="order.number"
        class="flex gap-6 py-4 tabular-nums"
      >
        <NuxtLink
          :to="`/orders/${order.number}`"
          class="font-bold text-primary hover:underline"
        >Order {{ order.number }}</NuxtLink>
        <span class="grow text-muted">{{ formatDate(order.placedAt) }}</span>
        <span>{{ formatMoney(order.totalCents) }}</span>
      </li>
    </ul>
  </div>
</template>
