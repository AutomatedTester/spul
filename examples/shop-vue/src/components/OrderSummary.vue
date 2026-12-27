<script setup lang="ts">
import type { Quote } from '@/api/types'
import { formatMoney } from '@/utils/format'

defineProps<{ quote: Quote }>()
</script>

<template>
  <table class="summary">
    <caption>
      Order summary
    </caption>
    <tbody>
      <tr>
        <th scope="row">Subtotal</th>
        <td>{{ formatMoney(quote.subtotal_cents) }}</td>
      </tr>
      <tr v-if="quote.discount">
        <th scope="row">Discount {{ quote.discount.code }} ({{ quote.discount.percent }}%)</th>
        <td>−{{ formatMoney(quote.discount.cents) }}</td>
      </tr>
      <tr>
        <th scope="row">VAT</th>
        <td>{{ formatMoney(quote.tax_cents) }}</td>
      </tr>
      <tr class="total">
        <th scope="row">Total</th>
        <td>{{ formatMoney(quote.total_cents) }}</td>
      </tr>
    </tbody>
  </table>
</template>

<style scoped>
.summary {
  width: 100%;
  border-collapse: collapse;
}

caption {
  padding-bottom: 0.75rem;
  font-family: var(--serif);
  font-size: 1.25rem;
  text-align: left;
}

th {
  font-weight: 400;
  text-align: left;
}

th,
td {
  padding: 0.5rem 0;
}

td {
  font-variant-numeric: tabular-nums;
  text-align: right;
}

.total > * {
  border-top: 1px solid var(--line);
  padding-top: 0.875rem;
  font-size: 1.125rem;
  font-weight: 650;
}
</style>
