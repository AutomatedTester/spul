<script setup lang="ts">
import { RouterLink } from 'vue-router'
</script>

<template>
  <h1>Page not found</h1>
  <p>The page may have moved, or the address may be mistyped.</p>
  <p><RouterLink :to="{ name: 'catalogue' }">Go to the catalogue</RouterLink></p>
</template>
