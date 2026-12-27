import { queryOptions } from '@tanstack/react-query'
import { api } from './client'
import type { Card, Order, OrderSummary } from './types'

export const cardsQuery = queryOptions({
  queryKey: ['cards'],
  queryFn: async ({ signal }) => (await api.get<{ cards: Card[] }>('/cards', signal)).cards,
})

export const ordersQuery = queryOptions({
  queryKey: ['orders'],
  queryFn: async ({ signal }) => (await api.get<{ orders: OrderSummary[] }>('/orders', signal)).orders,
})

export const orderQuery = (number: string) =>
  queryOptions({
    queryKey: ['orders', number],
    queryFn: async ({ signal }) =>
      (await api.get<{ order: Order }>(`/orders/${encodeURIComponent(number)}`, signal)).order,
  })
