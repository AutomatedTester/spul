<script setup lang="ts">
defineProps<{ slug: string }>()
</script>

<template>
  <svg class="art" viewBox="0 0 160 120" aria-hidden="true" focusable="false">
    <template v-if="slug === 'house-blend-beans'">
      <path class="solid" d="M52 26h56l6 14v62H46V40z" />
      <path class="paper" d="M54 54h52v28H54z" />
      <ellipse class="solid" cx="80" cy="68" rx="7" ry="10" transform="rotate(30 80 68)" />
      <path class="line" d="M76 60q8 8 8 16" />
    </template>
    <template v-else-if="slug === 'enamel-mug'">
      <path class="solid" d="M44 36h60v52a10 10 0 0 1-10 10H54a10 10 0 0 1-10-10z" />
      <path class="rim" d="M41 36h66" />
      <path class="handle" d="M104 48h8a12 12 0 0 1 12 12v6a12 12 0 0 1-12 12h-8" />
    </template>
    <template v-else-if="slug === 'paper-filters'">
      <path class="paper" d="M36 34h88L98 96H62z" />
      <path class="line dark" d="M46 34l22 62M114 34L92 96M80 34v62" />
    </template>
    <template v-else-if="slug === 'hand-grinder'">
      <rect class="solid" x="60" y="42" width="40" height="60" rx="6" />
      <path class="handle" d="M80 42V26h34" />
      <circle class="solid" cx="116" cy="26" r="7" />
      <path class="line" d="M60 72h40" />
    </template>
    <circle v-else class="solid" cx="80" cy="60" r="28" />
  </svg>
</template>

<style scoped>
.art {
  display: block;
  width: 100%;
  border-radius: var(--radius);
  background: var(--sage);
}

.solid {
  fill: var(--forest);
}

.paper {
  fill: var(--cream);
}

.line,
.rim,
.handle {
  fill: none;
  stroke: var(--cream);
  stroke-width: 2.5;
}

.line.dark {
  stroke: var(--sage);
}

.rim {
  stroke: var(--clay);
  stroke-width: 5;
  stroke-linecap: round;
}

.handle {
  stroke: var(--forest);
  stroke-width: 7;
}
</style>
