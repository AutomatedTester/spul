import { queryOptions, skipToken, useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { forgetBasketId, readBasketId, rememberBasketId, useBasketId } from '../lib/basketId'
import { api, isRefusal } from './client'
import { orderQuery, ordersQuery } from './orders'
import type { Basket, Delivery, Order } from './types'

type BasketReply = { cart: Basket }

/** The API has lost this basket, or has turned it into an order. */
const isOver = (error: unknown) => isRefusal(error, 'unknown_cart') || isRefusal(error, 'cart_closed')

const basketQuery = (id: number | null) =>
  queryOptions({
    queryKey: ['basket', id],
    queryFn:
      id === null
        ? skipToken
        : async ({ signal }) => {
            try {
              return (await api.get<BasketReply>(`/carts/${id}`, signal)).cart
            } catch (error) {
              if (isOver(error)) forgetBasketId(id)
              throw error
            }
          },
  })

/** Asks for the basket again after a change that failed: the API may have
 * saved it before something went wrong. */
function askAgain(queryClient: QueryClient) {
  const id = readBasketId()
  if (id !== null) void queryClient.invalidateQueries(basketQuery(id))
}

/** This browser's basket. `basket` is null when it has none yet, and
 * undefined while it is on its way. */
export function useBasket() {
  const id = useBasketId()
  const { data, isError, refetch } = useQuery(basketQuery(id))
  return { basket: id === null ? null : data, isError: id !== null && isError, refetch }
}

/** A change to the basket this browser has. Changes are sent one at a time,
 * in the order they were made, and each answer is the whole basket. */
function useBasketChange<Change>(send: (id: number, change: Change) => Promise<BasketReply>) {
  const queryClient = useQueryClient()
  return useMutation({
    scope: { id: 'basket' },
    mutationFn: async (change: Change) => {
      const id = readBasketId()
      if (id === null) return null
      try {
        return (await send(id, change)).cart
      } catch (error) {
        if (isOver(error)) forgetBasketId(id)
        throw error
      }
    },
    onSuccess: async (basket) => {
      if (basket === null) return
      const { queryKey } = basketQuery(basket.id)
      // An answer to a question asked before the change must not undo it.
      await queryClient.cancelQueries({ queryKey })
      queryClient.setQueryData(queryKey, basket)
    },
    onError: () => askAgain(queryClient),
  })
}

export function useSetQuantity() {
  return useBasketChange((id, { sku, quantity }: { sku: string; quantity: number }) =>
    api.put(`/carts/${id}/items/${encodeURIComponent(sku)}`, { quantity }),
  )
}

export function useApplyCode() {
  return useBasketChange((id, code: string) => api.put(`/carts/${id}/code`, { code }))
}

export function useRemoveCode() {
  return useBasketChange<void>((id) => api.delete(`/carts/${id}/code`))
}

/** Adds to the basket, starting one if this browser has none that is open. */
export function useAddToBasket() {
  const queryClient = useQueryClient()
  return useMutation({
    scope: { id: 'basket' },
    mutationFn: async (item: { sku: string; quantity: number }) => {
      const add = async (id: number) => (await api.post<BasketReply>(`/carts/${id}/items`, item)).cart
      const id = readBasketId()
      if (id !== null) {
        try {
          return await add(id)
        } catch (error) {
          if (!isOver(error)) throw error
        }
      }
      const { cart } = await api.post<BasketReply>('/carts')
      rememberBasketId(cart.id)
      return add(cart.id)
    },
    onSuccess: async (basket) => {
      const { queryKey } = basketQuery(basket.id)
      await queryClient.cancelQueries({ queryKey })
      queryClient.setQueryData(queryKey, basket)
    },
    onError: () => askAgain(queryClient),
  })
}

/** Pays for the basket. Its result is the order's number: the one this makes,
 * or the one that another tab has already made of it. */
export function useCheckout() {
  const queryClient = useQueryClient()
  return useMutation({
    scope: { id: 'basket' },
    mutationFn: async ({ basket, ...payment }: { basket: Basket; card: number; delivery: Delivery }) => {
      try {
        const { order } = await api.post<{ order: Order }>(`/carts/${basket.id}/checkout`, payment)
        queryClient.setQueryData(orderQuery(String(order.number)).queryKey, order)
        return order.number
      } catch (error) {
        if (isRefusal(error, 'cart_closed')) return Number(error.body.order)
        throw error
      }
    },
    // Here, and not where it is called: the basket is over even if the
    // customer has left the page by now.
    onSuccess: (_, { basket }) => {
      forgetBasketId(basket.id)
      return queryClient.invalidateQueries({ queryKey: ordersQuery.queryKey, exact: true, refetchType: 'none' })
    },
    onError: (error, { basket }) => {
      if (isRefusal(error, 'unknown_cart')) forgetBasketId(basket.id)
      // Another tab has emptied it.
      if (isRefusal(error, 'cart_empty')) return queryClient.invalidateQueries(basketQuery(basket.id))
    },
  })
}
