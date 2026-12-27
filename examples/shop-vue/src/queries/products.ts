import { toValue, type MaybeRefOrGetter } from 'vue'
import { useQuery } from '@pinia/colada'
import { getProduct, listProducts } from '@/api/products'

export function useProducts(search: MaybeRefOrGetter<string>) {
  return useQuery({
    key: () => ['products', { search: toValue(search) }],
    query: () => listProducts(toValue(search)),
    staleTime: 60_000,
  })
}

export function useProduct(slug: MaybeRefOrGetter<string>) {
  return useQuery({
    key: () => ['products', toValue(slug)],
    query: () => getProduct(toValue(slug)),
    staleTime: 60_000,
  })
}
