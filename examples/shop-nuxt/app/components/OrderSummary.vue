<script setup lang="ts">
import type { Totals } from '~~/server/services/pricing'

defineProps<{ totals: Totals }>()
</script>

<template>
  <table class="w-full tabular-nums [&_td]:text-right [&_td]:py-1.5 [&_th]:py-1.5 [&_th]:text-left [&_th]:font-normal">
    <caption class="mb-3 text-left text-lg font-bold">
      Order summary
    </caption>
    <tbody>
      <tr>
        <th scope="row">
          Subtotal
        </th>
        <td>{{ formatMoney(totals.subtotalCents) }}</td>
      </tr>
      <tr v-if="totals.discount">
        <th scope="row">
          Discount {{ totals.discount.code }} ({{ totals.discount.percent }}%)
        </th>
        <td>−{{ formatMoney(totals.discount.cents) }}</td>
      </tr>
      <tr>
        <th scope="row">
          VAT
        </th>
        <td>{{ formatMoney(totals.vatCents) }}</td>
      </tr>
      <tr class="border-t border-accented text-lg [&>*]:font-bold!">
        <th scope="row">
          Total
        </th>
        <td>{{ formatMoney(totals.totalCents) }}</td>
      </tr>
    </tbody>
  </table>
</template>
