<script setup lang="ts">
const route = useRoute()
const { count } = useBasket()

const { reread } = useBasketChanges()
const onFocus = () => reread().catch(() => {})
onMounted(() => window.addEventListener('focus', onFocus))
onUnmounted(() => window.removeEventListener('focus', onFocus))
</script>

<template>
  <div class="flex min-h-screen flex-col">
    <header class="border-b-4 border-primary bg-inverted text-inverted">
      <UContainer class="flex flex-wrap items-baseline justify-between gap-x-8 gap-y-2 py-5">
        <p class="text-xl font-black uppercase tracking-tight">
          Second Crack
        </p>
        <nav
          aria-label="Shop"
          class="-mx-3 flex gap-1 [&_a]:px-3 [&_a]:py-1 [&_a:hover]:underline"
        >
          <NuxtLink
            to="/"
            exact-active-class="font-bold"
          >Catalogue</NuxtLink>
          <NuxtLink
            to="/basket"
            active-class="font-bold"
          >
            Basket
            <span
              v-if="count > 0 && route.path !== '/basket'"
              aria-hidden="true"
              class="tabular-nums"
            >({{ count }})</span>
          </NuxtLink>
          <NuxtLink
            to="/orders"
            active-class="font-bold"
          >Orders</NuxtLink>
        </nav>
      </UContainer>
    </header>
    <UContainer
      as="main"
      class="grow py-10 sm:py-14"
    >
      <slot />
    </UContainer>
    <footer class="border-t border-default py-6 text-center text-sm text-muted">
      Second Crack roasts on Tuesdays and posts on Wednesdays.
    </footer>
  </div>
</template>
