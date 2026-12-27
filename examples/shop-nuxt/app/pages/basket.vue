<script setup lang="ts">
useHead({ title: 'Basket' })

const { basket, lines, refresh } = useBasket()
const { changeQuantity, remove } = useBasketChanges()
const failed = ref(false)

async function attempt(change: Promise<void>) {
  failed.value = false
  await change.catch(() => (failed.value = true))
}
</script>

<template>
  <div>
    <PageTitle>Basket</PageTitle>
    <LoadError
      v-if="failed"
      class="mb-6"
      :retryable="false"
    />
    <LoadError
      v-if="!basket"
      @retry="refresh()"
    />
    <EmptyBasket v-else-if="lines.length === 0" />
    <div
      v-else
      class="grid items-start gap-10 lg:grid-cols-[1fr_22rem]"
    >
      <div>
        <BasketLine
          v-for="line in lines"
          :key="line.sku"
          :line="line"
          @change="by => attempt(changeQuantity(line.sku, by))"
          @remove="attempt(remove(line.sku))"
        />
      </div>
      <UCard :ui="{ body: 'space-y-6' }">
        <OrderSummary :totals="basket" />
        <DiscountCode :basket="basket" />
        <UButton
          to="/checkout"
          size="lg"
          block
        >
          Check out
        </UButton>
      </UCard>
    </div>
  </div>
</template>
