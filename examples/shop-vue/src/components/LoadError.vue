<script setup lang="ts">
defineProps<{ retry?: () => unknown }>()
</script>

<template>
  <div class="notice notice-bad" role="alert">
    <p>Something went wrong. Try again in a moment.</p>
    <button v-if="retry" type="button" class="button-quiet" @click="retry()">Try again</button>
  </div>
</template>
