<script setup lang="ts">
import { computed, ref } from 'vue'
import { isRefusal } from '@/api/client'
import type { Cart, CodeRefusal } from '@/api/types'
import FormField from '@/components/FormField.vue'
import LoadError from '@/components/LoadError.vue'
import { useDiscountCode } from '@/queries/basket'
import { describeCodeRefusal } from '@/utils/format'

defineProps<{ cart: Cart }>()

const { apply, remove } = useDiscountCode()
const typed = ref('')
const asked = ref('')
const blank = ref(false)

const refusal = computed(() => {
  const error = apply.error.value
  return isRefusal(error, 'unknown_code', 'code_needs_more', 'bad_code')
    ? (error.body as CodeRefusal)
    : undefined
})
const problem = computed(() => {
  if (blank.value) return 'Enter a discount code.'
  return refusal.value && describeCodeRefusal(refusal.value, asked.value)
})
const failed = computed(() => remove.error.value ?? (refusal.value ? null : apply.error.value))

async function submit() {
  asked.value = typed.value.trim().toUpperCase()
  blank.value = asked.value === ''
  if (blank.value) return
  try {
    await apply.mutateAsync(asked.value)
    typed.value = ''
  } catch {
    // Shown from `apply.error`.
  }
}
</script>

<template>
  <section class="code" aria-label="Discount">
    <template v-if="cart.code">
      <p v-if="cart.code_refused">{{ describeCodeRefusal(cart.code_refused, cart.code) }}</p>
      <p v-else>{{ cart.code }} applied.</p>
      <button type="button" class="button-link" @click="remove.mutate()">
        Remove {{ cart.code }}
      </button>
    </template>
    <form v-else novalidate @submit.prevent="submit">
      <FormField
        v-model="typed"
        label="Discount code"
        autocomplete="off"
        autocapitalize="characters"
        spellcheck="false"
        :error="problem"
      />
      <button type="submit" class="button-quiet">Apply</button>
    </form>
    <LoadError v-if="failed" />
  </section>
</template>

<style scoped>
.code {
  margin: 1.5rem 0;
}

form {
  display: grid;
  grid-template-columns: 1fr auto;
  gap: 0.75rem;
  align-items: start;
}

form button {
  /* In line with the box, below its label. */
  margin-top: 1.75rem;
}

p {
  margin: 0;
}
</style>
