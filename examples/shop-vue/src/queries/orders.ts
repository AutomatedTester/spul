import { toValue, type MaybeRefOrGetter } from 'vue'
import { useQuery } from '@pinia/colada'
import { getOrder, listOrders } from '@/api/orders'

export const ORDER_KEYS = {
  root: ['orders'] as const,
  one: (number: string) => ['orders', number] as const,
}

export function useOrders() {
  return useQuery({ key: ORDER_KEYS.root, query: listOrders, staleTime: 0 })
}

export function useOrder(number: MaybeRefOrGetter<string>) {
  return useQuery({
    key: () => ORDER_KEYS.one(toValue(number)),
    query: () => getOrder(toValue(number)),
    // Its receipt is sent after it is placed, so what we hold is soon out of date.
    staleTime: 0,
  })
}
