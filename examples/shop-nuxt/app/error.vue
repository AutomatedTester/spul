<script setup lang="ts">
import type { NuxtError } from '#app'

const { error } = defineProps<{ error: NuxtError }>()
const isMissing = computed(() => error.statusCode === 404)
useHead({ title: () => (isMissing.value ? 'Page not found' : 'Out of order') })

const reload = () => window.location.reload()
</script>

<template>
  <UApp>
    <NuxtLayout>
      <template v-if="isMissing">
        <PageTitle>Page not found</PageTitle>
        <p class="mb-6 text-muted">
          There is nothing at this address. It may have been mistyped, or have moved.
        </p>
        <UButton to="/">
          Go to the catalogue
        </UButton>
      </template>
      <template v-else>
        <PageTitle>Out of order</PageTitle>
        <LoadError @retry="reload" />
      </template>
    </NuxtLayout>
  </UApp>
</template>
