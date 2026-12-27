<script setup lang="ts">
import { computed, ref, watchEffect } from 'vue'
import { isRefusal } from '@/api/client'
import LoadError from '@/components/LoadError.vue'
import LoadingState from '@/components/LoadingState.vue'
import ProductArt from '@/components/ProductArt.vue'
import { MAX_QUANTITY, useAddToBasket } from '@/queries/basket'
import { useProduct } from '@/queries/products'
import { formatMoney } from '@/utils/format'
import NotFoundView from './NotFoundView.vue'

const props = defineProps<{ slug: string }>()

const { data: product, error, refetch } = useProduct(() => props.slug)
const isUnknown = computed(() => isRefusal(error.value, 'unknown_product'))
watchEffect(() => {
  if (product.value) document.title = `${product.value.name} · Fieldcup Coffee`
})

// v-model.number leaves an empty box as an empty string.
const quantity = ref<number | ''>(1)
const badQuantity = ref(false)
const added = ref('')
const add = useAddToBasket()
const problem = computed(() => {
  if (badQuantity.value) return `Choose a quantity from 1 to ${MAX_QUANTITY}.`
  if (isRefusal(add.error.value, 'bad_quantity')) {
    return `A basket holds at most ${MAX_QUANTITY} of one product.`
  }
  return undefined
})

async function submit() {
  const wanted = quantity.value
  const item = product.value
  if (!item || add.isLoading.value) return
  added.value = ''
  badQuantity.value =
    wanted === '' || !Number.isInteger(wanted) || wanted < 1 || wanted > MAX_QUANTITY
  if (badQuantity.value || wanted === '') return
  try {
    await add.mutateAsync({ sku: item.sku, quantity: wanted })
    added.value = `Added ${wanted} × ${item.name} to your basket.`
  } catch {
    // Shown from `add.error`.
  }
}
</script>

<template>
  <NotFoundView v-if="isUnknown" />
  <LoadError v-else-if="error && !product" :retry="refetch" />
  <LoadingState v-else-if="!product" />
  <article v-else>
    <ProductArt :slug="product.slug" />
    <div>
      <h1>{{ product.name }}</h1>
      <p class="price">{{ formatMoney(product.unit_cents) }}</p>
      <p>{{ product.description }}</p>
      <form novalidate @submit.prevent="submit">
        <div class="field">
          <label for="quantity">Quantity</label>
          <input
            id="quantity"
            v-model.number="quantity"
            type="number"
            inputmode="numeric"
            min="1"
            :max="MAX_QUANTITY"
            :aria-invalid="problem ? true : undefined"
            :aria-describedby="problem ? 'quantity-error' : undefined"
          />
        </div>
        <button type="submit">Add to basket</button>
        <p v-if="problem" id="quantity-error" class="field-error">{{ problem }}</p>
      </form>
      <p class="added" role="status">{{ added }}</p>
      <LoadError v-if="add.error.value && !problem" />
    </div>
  </article>
</template>

<style scoped>
article {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 20rem), 1fr));
  gap: 2rem 3rem;
  align-items: start;
}

.price {
  font-size: 1.25rem;
}

form {
  display: flex;
  flex-wrap: wrap;
  align-items: end;
  gap: 0.75rem;
  margin-top: 2rem;
}

form .field {
  margin: 0;
}

form input {
  width: 6rem;
}

form .field-error {
  flex-basis: 100%;
}

.added {
  min-height: 1.5rem;
  color: var(--forest);
  font-weight: 600;
}
</style>
