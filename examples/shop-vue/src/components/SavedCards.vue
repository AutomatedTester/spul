<script setup lang="ts">
import { useId } from 'vue'
import type { Card } from '@/api/types'
import { describeCard } from '@/utils/format'

defineProps<{ cards: Card[]; error?: string }>()
const chosen = defineModel<number>()
const id = useId()
</script>

<template>
  <fieldset :aria-describedby="error ? `${id}-error` : undefined">
    <legend>Pay with</legend>
    <label v-for="card in cards" :key="card.id" class="card" :class="{ expired: card.expired }">
      <input
        v-model="chosen"
        type="radio"
        :name="id"
        :value="card.id"
        :aria-invalid="error ? true : undefined"
      />
      <span>{{ describeCard(card) }}</span>
    </label>
    <p v-if="error" :id="`${id}-error`" class="field-error">{{ error }}</p>
  </fieldset>
</template>

<style scoped>
.card {
  display: flex;
  align-items: center;
  gap: 0.75rem;
  margin-bottom: 0.5rem;
  padding: 0.875rem 1rem;
  border: 1px solid var(--line);
  border-radius: var(--radius);
  background: #fff;
  cursor: pointer;
}

.card:has(:checked) {
  border-color: var(--forest);
  box-shadow: inset 0 0 0 1px var(--forest);
}

.expired {
  color: var(--ink-soft);
}

input {
  accent-color: var(--forest);
}
</style>
