<script setup lang="ts">
import { computed, nextTick, onUnmounted, ref } from 'vue'
import { RouterLink, useRouter } from 'vue-router'
import { useForm } from 'vee-validate'
import { isRefusal } from '@/api/client'
import type { Delivery } from '@/api/types'
import FormField from '@/components/FormField.vue'
import LoadError from '@/components/LoadError.vue'
import LoadingState from '@/components/LoadingState.vue'
import OrderSummary from '@/components/OrderSummary.vue'
import SavedCards from '@/components/SavedCards.vue'
import { useBasket, useCards, useCheckOut } from '@/queries/basket'
import { useBasketStore } from '@/stores/basket'
import { BAD_POSTCODE, checkDelivery } from '@/utils/delivery'
import { formatMoney } from '@/utils/format'

const router = useRouter()
const store = useBasketStore()
const basket = useBasket()
const cards = useCards()
const pay = useCheckOut()

const { defineField, errors, handleSubmit, setErrors } = useForm<Delivery & { card?: number }>({
  initialValues: { name: '', address: '', town: '', postcode: '', card: undefined },
  validationSchema: {
    name: (value?: string) => checkDelivery('name', value),
    address: (value?: string) => checkDelivery('address', value),
    town: (value?: string) => checkDelivery('town', value),
    postcode: (value?: string) => checkDelivery('postcode', value),
    card: (value?: number) => value !== undefined || 'Choose a card.',
  },
})

/** Nothing is called wrong until paying is tried. After that, it is as it is put right. */
const lazily = (state: { errors: string[] }) => ({
  validateOnBlur: false,
  validateOnChange: false,
  validateOnInput: false,
  validateOnModelUpdate: state.errors.length > 0,
})
const [name, nameAttrs] = defineField('name', lazily)
const [address, addressAttrs] = defineField('address', lazily)
const [town, townAttrs] = defineField('town', lazily)
const [postcode, postcodeAttrs] = defineField('postcode', lazily)
const [card] = defineField('card', lazily)

/** From paying until the order's page is there, so that one press pays once. */
const isPaying = ref(false)
let isHere = true
onUnmounted(() => (isHere = false))

const form = ref<HTMLFormElement>()
async function focusFirstProblem() {
  await nextTick()
  form.value?.querySelector<HTMLElement>('[aria-invalid="true"]')?.focus()
}

const submit = handleSubmit(async ({ card, ...typed }) => {
  if (card === undefined || isPaying.value) return
  const delivery = {
    name: typed.name.trim(),
    address: typed.address.trim(),
    town: typed.town.trim(),
    postcode: typed.postcode.trim().toUpperCase(),
  }
  const cart = store.cartId
  isPaying.value = true
  try {
    const order = await pay.mutateAsync({ card, delivery })
    store.justPlaced = order
    // Someone who has gone elsewhere meanwhile is left there. Orders has it.
    if (isHere) await router.replace({ name: 'order', params: { number: order } }).catch(() => {})
    // Only now, so that this page never says the basket is empty on its way out.
    store.forget(cart)
  } catch (error) {
    if (!isRefusal(error, 'bad_delivery')) return
    const fields = error.body.fields as (keyof Delivery)[]
    setErrors(
      Object.fromEntries(
        fields.map((field) => {
          const problem = checkDelivery(field, delivery[field])
          return [field, problem === true ? BAD_POSTCODE : problem]
        }),
      ),
    )
    await focusFirstProblem()
  } finally {
    isPaying.value = false
  }
}, focusFirstProblem)

const declined = computed(() => {
  if (!isRefusal(pay.error.value, 'card_expired')) return undefined
  const { brand, last4, expiry } = pay.error.value.body.card as Record<string, string>
  return `Your ${brand} ending ${last4} expired in ${expiry}. Choose another card.`
})
const failed = computed(
  () => pay.error.value && !isRefusal(pay.error.value, 'card_expired', 'bad_delivery'),
)

const loadError = computed(
  () => (!basket.cart.value && basket.error.value) || (!cards.data.value && cards.error.value),
)
function reload() {
  if (basket.error.value) basket.refetch()
  if (cards.error.value) cards.refetch()
}
</script>

<template>
  <h1>Checkout</h1>
  <LoadError v-if="loadError" :retry="reload" />
  <LoadingState v-else-if="basket.isPending.value || !cards.data.value" />
  <template v-else-if="!basket.cart.value || basket.lines.value.length === 0">
    <p>Your basket is empty.</p>
    <p><RouterLink :to="{ name: 'catalogue' }">Find something you like</RouterLink></p>
  </template>
  <form v-else ref="form" class="split" novalidate @submit="submit">
    <div>
      <fieldset>
        <legend>Deliver to</legend>
        <FormField
          v-model="name"
          v-bind="nameAttrs"
          label="Full name"
          autocomplete="name"
          :error="errors.name"
        />
        <FormField
          v-model="address"
          v-bind="addressAttrs"
          label="Address"
          autocomplete="street-address"
          :error="errors.address"
        />
        <FormField
          v-model="town"
          v-bind="townAttrs"
          label="Town or city"
          autocomplete="address-level2"
          :error="errors.town"
        />
        <FormField
          v-model="postcode"
          v-bind="postcodeAttrs"
          label="Postcode"
          autocomplete="postal-code"
          :error="errors.postcode"
        />
      </fieldset>
      <SavedCards v-model="card" :cards="cards.data.value" :error="errors.card" />
    </div>
    <aside class="panel" aria-label="Your order">
      <OrderSummary :quote="basket.cart.value.quote" />
      <div v-if="declined" class="notice notice-bad" role="alert">
        <p>{{ declined }}</p>
      </div>
      <LoadError v-else-if="failed" />
      <button type="submit" class="button" :aria-disabled="isPaying">
        Pay {{ formatMoney(basket.cart.value.quote.total_cents) }}
      </button>
    </aside>
  </form>
</template>

<style scoped>
.panel {
  display: grid;
  gap: 1.5rem;
}
</style>
