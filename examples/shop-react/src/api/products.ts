import { keepPreviousData, queryOptions } from '@tanstack/react-query'
import { api } from './client'
import type { Product } from './types'

const FIVE_MINUTES = 5 * 60 * 1000

export const productsQuery = (search: string) =>
  queryOptions({
    queryKey: ['products', { search }],
    queryFn: async ({ signal }) => {
      const query = search === '' ? '' : `?${new URLSearchParams({ q: search })}`
      return (await api.get<{ products: Product[] }>(`/products${query}`, signal)).products
    },
    staleTime: FIVE_MINUTES,
    placeholderData: keepPreviousData,
  })

export const productQuery = (slug: string) =>
  queryOptions({
    queryKey: ['product', slug],
    queryFn: async ({ signal }) =>
      (await api.get<{ product: Product }>(`/products/${encodeURIComponent(slug)}`, signal)).product,
    staleTime: FIVE_MINUTES,
  })
