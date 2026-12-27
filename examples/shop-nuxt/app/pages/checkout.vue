<script setup lang="ts">
import type { FormErrorEvent, FormSubmitEvent } from '@nuxt/ui'

useHead({ title: 'Checkout' })

const { basket, lines, refresh: refreshBasket } = useBasket()
const { data: cards, refresh: refreshCards } = await useFetch('/api/cards')
const choices = computed(() => cards.value?.map(card => ({
  value: card.id,
  label: `${card.brand} ending ${card.last4}, ${card.expired ? 'expired' : 'expires'} ${card.expiry}`,
})))

const formSchema = checkoutSchema.omit({ totalCents: true })
const state = reactive({
  name: '',
  address: '',
  town: '',
  postcode: '',
  cardId: undefined as number | undefined,
})
const form = useTemplateRef('form')
const isPaying = ref(false)
/** Why nothing was paid, when it is for the person to put right. */
const declined = ref<string>()
const failed = ref(false)

const justPlaced = useJustPlaced()
let isHere = true
onUnmounted(() => (isHere = false))

async function focusFirst({ errors }: FormErrorEvent) {
  await nextTick()
  const id = errors[0]?.id
  if (id) document.getElementById(id)?.focus()
}

async function pay({ data }: FormSubmitEvent<Omit<Checkout, 'totalCents'>>) {
  if (isPaying.value || !basket.value) return
  isPaying.value = true
  declined.value = undefined
  failed.value = false
  try {
    const { number } = await $fetch('/api/orders', { method: 'POST', body: { ...data, totalCents: basket.value.totalCents } })
    justPlaced.value = number
    // Someone who has gone elsewhere meanwhile is left there. Orders has it.
    if (isHere) await navigateTo(`/orders/${number}`, { replace: true })
    // Only now, so that this page never says the basket is empty on its way out.
    await refreshNuxtData('basket')
  } catch (error) {
    const refusal = refusalOf(error)
    if (refusal?.reason === 'card_expired') {
      declined.value = `Your ${refusal.card} expired in ${refusal.expiry}. Choose another card.`
    } else if (refusal?.reason === 'bad_request') {
      form.value?.setErrors(refusal.problems as { name: string, message: string }[])
    } else if (refusal?.reason === 'basket_empty') {
      await refreshBasket()
    } else if (refusal?.reason === 'total_changed') {
      await refreshBasket()
      declined.value = 'Your basket has changed since this page was opened. Check the total, then pay again.'
    } else {
      failed.value = true
    }
  } finally {
    isPaying.value = false
  }
}
</script>

<template>
  <div>
    <PageTitle>Checkout</PageTitle>
    <LoadError
      v-if="!basket || !choices"
      @retry="refreshBasket(), refreshCards()"
    />
    <EmptyBasket v-else-if="lines.length === 0" />
    <UForm
      v-else
      ref="form"
      :schema="formSchema"
      :loading-auto="false"
      method="post"
      :state="state"
      :validate-on="['input', 'change']"
      class="grid items-start gap-10 lg:grid-cols-[1fr_22rem]"
      @submit="pay"
      @error="focusFirst"
    >
      <div class="space-y-5">
        <h2 class="text-xl font-bold">
          Delivery
        </h2>
        <UFormField
          name="name"
          label="Full name"
        >
          <UInput
            v-model="state.name"
            autocomplete="name"
            size="lg"
            class="w-full"
          />
        </UFormField>
        <UFormField
          name="address"
          label="Address"
        >
          <UInput
            v-model="state.address"
            autocomplete="street-address"
            size="lg"
            class="w-full"
          />
        </UFormField>
        <UFormField
          name="town"
          label="Town or city"
        >
          <UInput
            v-model="state.town"
            autocomplete="address-level2"
            size="lg"
            class="w-full"
          />
        </UFormField>
        <UFormField
          name="postcode"
          label="Postcode"
        >
          <UInput
            v-model="state.postcode"
            autocomplete="postal-code"
            size="lg"
            class="w-40"
          />
        </UFormField>
        <UFormField
          name="cardId"
          class="pt-5"
        >
          <URadioGroup
            v-model="state.cardId"
            variant="table"
            :items="choices"
            :ui="{ legend: 'mb-4 text-xl font-bold' }"
            legend="Payment"
          />
        </UFormField>
      </div>
      <UCard :ui="{ body: 'space-y-6' }">
        <OrderSummary :totals="basket" />
        <UAlert
          v-if="declined"
          role="alert"
          color="error"
          variant="subtle"
          icon="i-lucide-circle-alert"
          :title="declined"
        />
        <LoadError
          v-if="failed"
          :retryable="false"
        />
        <UButton
          type="submit"
          size="lg"
          block
          :aria-disabled="isPaying"
          :class="{ 'opacity-60': isPaying }"
        >
          Pay {{ formatMoney(basket.totalCents) }}
        </UButton>
      </UCard>
    </UForm>
  </div>
</template>
