<script setup lang="ts">
const { retryable = true } = defineProps<{ retryable?: boolean }>()
defineEmits<{ retry: [] }>()
</script>

<template>
  <UAlert
    role="alert"
    color="error"
    variant="subtle"
    icon="i-lucide-cloud-alert"
    title="Something went wrong. Try again in a moment."
  >
    <template
      v-if="retryable"
      #description
    >
      <UButton
        color="error"
        variant="outline"
        size="sm"
        class="mt-2"
        @click="$emit('retry')"
      >
        Try again
      </UButton>
    </template>
  </UAlert>
</template>
