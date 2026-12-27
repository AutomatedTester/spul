import type { Basket } from '~~/server/services/basket'

/** This browser's basket, one copy for the whole page. */
export function useBasket() {
  const { data: basket, error, refresh } = useFetch('/api/basket', { key: 'basket' })
  const lines = computed(() => basket.value?.lines ?? [])
  const count = computed(() => lines.value.reduce((sum, line) => sum + line.quantity, 0))
  return { basket, lines, count, error, refresh }
}

// In the browser only: one change at a time, so that the last answer to arrive
// is to the last thing asked for.
let last: Promise<unknown> = Promise.resolve()

/** Ways to change it. Each keeps the basket the server answers with. */
export function useBasketChanges() {
  const { data: basket } = useNuxtData<Basket>('basket')

  function change(request: () => Promise<Basket>): Promise<void> {
    const turn = last.then(request).then((changed) => {
      basket.value = changed
    })
    last = turn.catch(() => {})
    return turn
  }

  const item = (sku: string) => `/api/basket/items/${encodeURIComponent(sku)}` as const

  return {
    /** Reads it again, in its turn: another tab may have changed it. */
    reread: () => change(() => $fetch('/api/basket')),
    add: (sku: string, quantity: number) =>
      change(() => $fetch('/api/basket/items', { method: 'POST', body: { sku, quantity } })),
    changeQuantity: (sku: string, by: number) =>
      change(() => $fetch<Basket>(item(sku), { method: 'PATCH', body: { by } })),
    remove: (sku: string) => change(() => $fetch<Basket>(item(sku), { method: 'DELETE' })),
    applyCode: (code: string) =>
      change(() => $fetch('/api/basket/code', { method: 'PUT', body: { code } })),
    removeCode: () => change(() => $fetch('/api/basket/code', { method: 'DELETE' })),
  }
}
