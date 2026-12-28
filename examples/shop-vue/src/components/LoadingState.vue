<script setup lang="ts">
withDefaults(defineProps<{ rows?: number }>(), { rows: 3 })
</script>

<template>
  <div class="loading" role="status">
    <span class="visually-hidden">Loading…</span>
    <span v-for="row in rows" :key="row" class="bar" aria-hidden="true"></span>
  </div>
</template>

<style scoped>
.loading {
  display: grid;
  gap: 1rem;
}

.bar {
  height: 4rem;
  border-radius: var(--radius);
  background: var(--sage);
  animation: breathe 1.4s ease-in-out infinite alternate;
}

@keyframes breathe {
  to {
    opacity: 0.45;
  }
}

@media (prefers-reduced-motion: reduce) {
  .bar {
    animation: none;
  }
}
</style>
