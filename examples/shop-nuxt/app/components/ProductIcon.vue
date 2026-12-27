<script setup lang="ts">
const { slug } = defineProps<{ slug: string }>()

const icons: Record<string, string> = {
  'house-blend-beans': 'i-lucide-bean',
  'enamel-mug': 'i-lucide-coffee',
  'paper-filters': 'i-lucide-filter',
  'hand-grinder': 'i-lucide-cog',
}
</script>

<template>
  <div
    class="grid aspect-4/3 place-items-center bg-elevated text-primary"
    aria-hidden="true"
  >
    <UIcon
      :name="icons[slug] ?? 'i-lucide-package'"
      class="size-1/3"
    />
  </div>
</template>
