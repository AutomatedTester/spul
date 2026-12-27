<script setup lang="ts">
import { RouterLink } from 'vue-router'
import BasketLine from '@/components/BasketLine.vue'
import DiscountCode from '@/components/DiscountCode.vue'
import LoadError from '@/components/LoadError.vue'
import LoadingState from '@/components/LoadingState.vue'
import OrderSummary from '@/components/OrderSummary.vue'
import { useBasket, useChangeQuantity } from '@/queries/basket'
import { useBasketStore } from '@/stores/basket'

const { cart, lines, isPending, error, refetch } = useBasket()
const store = useBasketStore()
const { mutate: change, error: changeError } = useChangeQuantity()
</script>

<template>
  <h1>Basket</h1>
  <LoadError v-if="error && !cart" :retry="refetch" />
  <LoadingState v-else-if="isPending" />
  <template v-else-if="!cart || lines.length === 0">
    <p v-if="store.paidElsewhere" class="notice notice-good">
      <span>
        What was here has been paid for. It is
        <RouterLink :to="{ name: 'order', params: { number: store.paidElsewhere } }"
          >Order {{ store.paidElsewhere }}</RouterLink
        >.
      </span>
    </p>
    <p>Your basket is empty.</p>
    <p><RouterLink :to="{ name: 'catalogue' }">Find something you like</RouterLink></p>
  </template>
  <div v-else class="split">
    <div>
      <LoadError v-if="changeError" />
      <BasketLine
        v-for="line in lines"
        :key="line.sku"
        :line="line"
        @change="(by) => change({ sku: line.sku, to: (quantity) => quantity + by })"
        @remove="change({ sku: line.sku, to: () => 0 })"
      />
    </div>
    <aside class="panel" aria-label="Your order">
      <OrderSummary :quote="cart.quote" />
      <DiscountCode :cart="cart" />
      <RouterLink class="button" :to="{ name: 'checkout' }">Check out</RouterLink>
    </aside>
  </div>
</template>
