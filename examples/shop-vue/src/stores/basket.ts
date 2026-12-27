import { ref } from 'vue'
import { defineStore } from 'pinia'
import { useLocalStorage } from '@vueuse/core'

/**
 * Which cart is this browser's. What is in it belongs to the API, and is read
 * through `queries/basket`.
 */
export const useBasketStore = defineStore('basket', () => {
  /** Empty until something is added, and again once the cart is paid for. */
  const cartId = useLocalStorage('fieldcup:cart', '')
  /** The order just paid for, until its page has said so. */
  const justPlaced = ref<number | null>(null)

  /** The order the last cart became without this page paying for it. */
  const paidElsewhere = ref<number | null>(null)

  /** Lets go of a cart, unless another has taken its place meanwhile. */
  function forget(id: string) {
    if (cartId.value === id) cartId.value = ''
  }

  /** Whether `order` was just paid for. True once. */
  function takeConfirmation(order: number): boolean {
    const confirmed = justPlaced.value === order
    justPlaced.value = null
    return confirmed
  }

  return { cartId, justPlaced, paidElsewhere, forget, takeConfirmation }
})
