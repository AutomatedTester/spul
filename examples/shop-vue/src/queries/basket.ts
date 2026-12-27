import { computed, ref } from 'vue'
import { useMutation, useQuery, useQueryCache } from '@pinia/colada'
import * as api from '@/api/carts'
import { isRefusal, type ApiError } from '@/api/client'
import type { Cart, Delivery } from '@/api/types'
import { useBasketStore } from '@/stores/basket'
import { ORDER_KEYS } from './orders'

export const MAX_QUANTITY = 99

const cartKey = (id: string) => ['carts', id] as const

/** Whether a first cart is being made, with something on its way into it. */
const isStarting = ref(false)

/** The cart is gone, or has been paid for in another tab. */
const isOver = (error: unknown): error is ApiError =>
  isRefusal(error, 'unknown_cart', 'cart_closed')

export function useBasket() {
  const store = useBasketStore()
  const { data, error, refetch } = useQuery({
    key: () => cartKey(store.cartId),
    enabled: () => store.cartId !== '',
    query: async (): Promise<Cart | null> => {
      const id = store.cartId
      try {
        return await api.getCart(id)
      } catch (error) {
        if (!isRefusal(error, 'unknown_cart')) throw error
        store.forget(id)
        return null
      }
    },
  })

  const cart = computed(() => (store.cartId === '' ? null : (data.value ?? null)))
  const lines = computed(() => cart.value?.quote.lines ?? [])
  const count = computed(() => lines.value.reduce((sum, line) => sum + line.quantity, 0))
  const isPending = computed(() =>
    store.cartId === '' ? isStarting.value : !cart.value && !error.value,
  )

  return { cart, lines, count, isPending, error, refetch }
}

/** One change to a cart at a time, each from where the last one left it. */
let last: Promise<unknown> = Promise.resolve()
function inTurn<T>(change: () => Promise<T>): Promise<T> {
  const turn = last.then(change, change)
  last = turn.catch(() => {})
  return turn
}

function useCartChange() {
  const store = useBasketStore()
  const cache = useQueryCache()

  function keep(cart: Cart) {
    const key = cartKey(String(cart.id))
    // An answer still on its way was asked for before this change.
    cache.cancelQueries({ key })
    cache.setQueryData(key, cart)
  }

  /** The cart as the API last gave it, with every change before this one in it. */
  const held = () => cache.getQueryData<Cart>(cartKey(store.cartId))

  /** Changes the cart there is. One that is over is forgotten instead. */
  function change(request: (id: string) => Promise<Cart> | undefined): Promise<void> {
    return inTurn(async () => {
      const id = store.cartId
      if (id === '') return
      try {
        const cart = await request(id)
        if (cart) keep(cart)
      } catch (error) {
        if (!isOver(error)) throw error
        if (typeof error.body.order === 'number') store.paidElsewhere = error.body.order
        store.forget(id)
      }
    })
  }

  return { store, held, keep, change }
}

export function useAddToBasket() {
  const { store, keep } = useCartChange()

  async function addToNewCart(sku: string, quantity: number) {
    isStarting.value = true
    try {
      const { id } = await api.createCart()
      const cart = await api.addItem(String(id), sku, quantity)
      keep(cart)
      store.cartId = String(id)
      store.paidElsewhere = null
    } finally {
      isStarting.value = false
    }
  }

  return useMutation({
    mutation: ({ sku, quantity }: { sku: string; quantity: number }) =>
      inTurn(async () => {
        if (store.cartId === '') return addToNewCart(sku, quantity)
        try {
          keep(await api.addItem(store.cartId, sku, quantity))
        } catch (error) {
          if (!isOver(error)) throw error
          await addToNewCart(sku, quantity)
        }
      }),
  })
}

/** Takes what to do to the quantity, not a total, so that quick taps add up. */
export function useChangeQuantity() {
  const { held, change } = useCartChange()
  return useMutation({
    mutation: ({ sku, to }: { sku: string; to: (quantity: number) => number }) =>
      change((id) => {
        const line = held()?.quote.lines.find((line) => line.sku === sku)
        if (!line) return
        const quantity = Math.min(Math.max(to(line.quantity), 0), MAX_QUANTITY)
        return api.setQuantity(id, sku, quantity)
      }),
  })
}

export function useDiscountCode() {
  const { change } = useCartChange()
  return {
    apply: useMutation({
      mutation: (code: string) => change((id) => api.applyCode(id, code)),
    }),
    remove: useMutation({ mutation: () => change((id) => api.removeCode(id)) }),
  }
}

export function useCards() {
  return useQuery({ key: ['cards'], query: api.listCards })
}

export function useCheckOut() {
  const { store } = useCartChange()
  const cache = useQueryCache()
  return useMutation({
    /** Pays for the basket, and gives the number of its order. */
    mutation: ({ card, delivery }: { card: number; delivery: Delivery }) =>
      inTurn(async () => {
        const id = store.cartId
        try {
          const order = await api.checkOut(id, card, delivery)
          return order.number
        } catch (error) {
          // Paid for already, by a payment whose answer was lost or in another tab.
          if (isRefusal(error, 'cart_closed') && typeof error.body.order === 'number') {
            return error.body.order
          }
          if (isRefusal(error, 'cart_empty', 'unknown_cart')) {
            await cache.invalidateQueries({ key: cartKey(id) })
          }
          throw error
        }
      }),
    onSuccess: async () => {
      await cache.invalidateQueries({ key: ORDER_KEYS.root })
    },
  })
}
