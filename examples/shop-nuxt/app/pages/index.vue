<script setup lang="ts">
useHead({ title: 'Catalogue' })

const route = useRoute()
/** What is searched for is in the address, so that it can be kept and shared. */
const search = computed(() => String([route.query.q].flat()[0] ?? '').trim())
const typed = ref(search.value)
watch(search, now => (typed.value = now))

const { data: products, status, error, refresh } = await useFetch('/api/products', {
  query: { q: search },
})

function submit() {
  const q = typed.value.trim()
  return navigateTo({ path: '/', query: q ? { q } : {} })
}
</script>

<template>
  <div>
    <PageTitle>Catalogue</PageTitle>
    <form
      role="search"
      class="mb-10 flex max-w-md gap-2"
      @submit.prevent="submit"
    >
      <UInput
        v-model="typed"
        name="q"
        type="search"
        size="lg"
        class="grow"
        icon="i-lucide-search"
        aria-label="Search products"
      />
      <UButton
        type="submit"
        size="lg"
      >
        Search
      </UButton>
    </form>

    <LoadError
      v-if="error"
      @retry="refresh()"
    />
    <div
      v-else-if="status === 'pending'"
      class="grid gap-6 sm:grid-cols-2 lg:grid-cols-4"
      aria-busy="true"
    >
      <USkeleton
        v-for="tile in 4"
        :key="tile"
        class="h-64"
      />
    </div>
    <p v-else-if="!products?.length">
      No products match “{{ search }}”.
    </p>
    <ul
      v-else
      aria-label="Products"
      class="grid gap-6 sm:grid-cols-2 lg:grid-cols-4"
    >
      <li
        v-for="product in products"
        :key="product.sku"
        class="border border-default"
      >
        <ProductIcon :slug="product.slug" />
        <div class="p-4">
          <h2 class="font-bold">
            <NuxtLink
              :to="`/products/${product.slug}`"
              class="hover:text-primary hover:underline"
            >{{ product.name }}</NuxtLink>
          </h2>
          <p class="text-muted tabular-nums">
            {{ formatMoney(product.unitCents) }}
          </p>
        </div>
      </li>
    </ul>
  </div>
</template>
