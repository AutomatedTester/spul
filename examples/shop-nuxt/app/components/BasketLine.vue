<script setup lang="ts">
import type { PricedLine } from '~~/server/services/pricing'

defineProps<{ line: PricedLine }>()
defineEmits<{ change: [by: number], remove: [] }>()
const id = useId()
</script>

<template>
  <div
    role="group"
    :aria-labelledby="id"
    class="flex flex-wrap items-center gap-x-6 gap-y-3 border-b border-default py-5"
  >
    <div class="grow">
      <h2
        :id="id"
        class="font-bold"
      >
        {{ line.name }}
      </h2>
      <p class="text-muted tabular-nums">
        {{ line.quantity }} × {{ formatMoney(line.unitCents) }}
      </p>
    </div>
    <div class="flex items-center gap-1">
      <UButton
        icon="i-lucide-minus"
        color="neutral"
        variant="outline"
        aria-label="One fewer"
        @click="$emit('change', -1)"
      />
      <UButton
        icon="i-lucide-plus"
        color="neutral"
        variant="outline"
        aria-label="One more"
        :disabled="line.quantity >= MAX_QUANTITY"
        @click="$emit('change', 1)"
      />
      <UButton
        color="neutral"
        variant="ghost"
        @click="$emit('remove')"
      >
        Remove
      </UButton>
    </div>
    <p class="w-24 text-right font-bold tabular-nums">
      {{ formatMoney(line.quantity * line.unitCents) }}
    </p>
  </div>
</template>
