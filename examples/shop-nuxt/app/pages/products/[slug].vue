<script setup lang="ts">
const route = useRoute()
const { data: product, error, refresh } = await useFetch(() => `/api/products/${encodeURIComponent(String(route.params.slug))}` as '/api/products/:slug')
if (error.value?.statusCode === 404) {
  throw createError({ statusCode: 404, message: 'No such product', fatal: true })
}
useHead({ title: () => product.value?.name ?? 'Product' })

const { add } = useBasketChanges()
const quantity = ref<number | null>(1)
const isAdding = ref(false)
const added = ref('')
const problem = ref<string>()
const failed = ref(false)

async function submit() {
  if (!product.value || isAdding.value) return
  const { sku, name } = product.value
  const wanted = quantity.value
  added.value = ''
  failed.value = false
  problem.value = wanted ? undefined : `Choose a quantity from 1 to ${MAX_QUANTITY}.`
  if (!wanted) return
  isAdding.value = true
  try {
    await add(sku, wanted)
    added.value = `Added ${wanted} × ${name} to your basket.`
  } catch (error) {
    if (refusalOf(error)?.reason === 'too_many') {
      problem.value = `A basket holds at most ${MAX_QUANTITY} of one product.`
    } else {
      failed.value = true
    }
  } finally {
    isAdding.value = false
  }
}
</script>

<template>
  <LoadError
    v-if="!product"
    @retry="refresh()"
  />
  <article
    v-else
    class="grid gap-10 md:grid-cols-2"
  >
    <ProductIcon :slug="product.slug" />
    <div>
      <PageTitle>{{ product.name }}</PageTitle>
      <p class="mb-4 text-2xl tabular-nums">
        {{ formatMoney(product.unitCents) }}
      </p>
      <p class="mb-8 text-muted">
        {{ product.description }}
      </p>
      <form
        class="flex items-start gap-3"
        novalidate
        @submit.prevent="submit"
      >
        <UFormField
          label="Quantity"
          :error="problem"
        >
          <UInputNumber
            v-model="quantity"
            :min="1"
            :max="MAX_QUANTITY"
            size="lg"
            class="w-32"
          />
        </UFormField>
        <UButton
          type="submit"
          size="lg"
          class="mt-6"
        >
          Add to basket
        </UButton>
      </form>
      <p
        role="status"
        class="mt-6 min-h-6 font-semibold text-primary"
      >
        {{ added }}
      </p>
      <LoadError
        v-if="failed"
        :retryable="false"
      />
    </div>
  </article>
</template>
