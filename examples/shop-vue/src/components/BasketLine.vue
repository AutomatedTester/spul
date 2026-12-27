<script setup lang="ts">
import { useId } from 'vue'
import type { QuoteLine } from '@/api/types'
import { MAX_QUANTITY } from '@/queries/basket'
import { formatMoney } from '@/utils/format'

defineProps<{ line: QuoteLine }>()
const emit = defineEmits<{ change: [by: number]; remove: [] }>()
const id = useId()
</script>

<template>
  <div class="line" role="group" :aria-labelledby="id">
    <h2 :id="id">{{ line.name }}</h2>
    <p class="price">{{ formatMoney(line.line_cents) }}</p>
    <p class="each">{{ line.quantity }} × {{ formatMoney(line.unit_cents) }}</p>
    <div class="actions">
      <button type="button" class="step" aria-label="One fewer" @click="emit('change', -1)">
        <span aria-hidden="true">−</span>
      </button>
      <button
        type="button"
        class="step"
        aria-label="One more"
        :disabled="line.quantity >= MAX_QUANTITY"
        @click="emit('change', 1)"
      >
        <span aria-hidden="true">+</span>
      </button>
      <button type="button" class="button-link" @click="emit('remove')">Remove</button>
    </div>
  </div>
</template>

<style scoped>
.line {
  display: grid;
  grid-template-columns: 1fr auto;
  gap: 0.25rem 1rem;
  align-items: center;
  padding: 1.25rem 0;
  border-bottom: 1px solid var(--line);
}

h2 {
  margin: 0;
  font-size: 1.125rem;
}

p {
  margin: 0;
  font-variant-numeric: tabular-nums;
}

.price {
  font-weight: 650;
}

.each {
  color: var(--ink-soft);
}

.actions {
  display: flex;
  align-items: center;
  gap: 0.5rem;
}

.step {
  width: 2.25rem;
  height: 2.25rem;
  padding: 0;
  border: 1px solid var(--line);
  background: transparent;
  color: var(--ink);
  font-size: 1.125rem;
}

.step:hover:not(:disabled) {
  background: var(--sage);
}
</style>
