<script setup lang="ts">
import type { Basket } from '~~/server/services/basket'

defineProps<{ basket: Pick<Basket, 'code' | 'codeProblem'> }>()

const { applyCode, removeCode } = useBasketChanges()
const state = reactive({ code: '' })
const form = useTemplateRef('form')
const failed = ref(false)

async function apply(code: string) {
  failed.value = false
  try {
    await applyCode(code)
    state.code = ''
  } catch (error) {
    const refusal = refusalOf(error)
    if (refusal?.reason === 'unknown_code' || refusal?.reason === 'code_needs_more') {
      form.value?.setErrors([{ name: 'code', message: describeCodeProblem(refusal as CodeProblem) }])
    } else {
      failed.value = true
    }
  }
}

async function remove() {
  failed.value = false
  await removeCode().catch(() => (failed.value = true))
}
</script>

<template>
  <div class="space-y-3">
    <div v-if="basket.code">
      <p>{{ basket.codeProblem ? describeCodeProblem(basket.codeProblem) : `${basket.code} applied.` }}</p>
      <UButton
        variant="link"
        class="px-0"
        @click="remove"
      >
        Remove {{ basket.code }}
      </UButton>
    </div>
    <UForm
      v-else
      ref="form"
      :schema="codeSchema"
      :state="state"
      :validate-on="[]"
      @submit="apply($event.data.code)"
    >
      <UFormField
        name="code"
        label="Discount code"
      >
        <UFieldGroup class="w-full">
          <UInput
            v-model="state.code"
            class="grow"
            autocomplete="off"
            autocapitalize="characters"
          />
          <UButton
            type="submit"
            color="neutral"
            variant="subtle"
          >
            Apply
          </UButton>
        </UFieldGroup>
      </UFormField>
    </UForm>
    <LoadError
      v-if="failed"
      :retryable="false"
    />
  </div>
</template>
