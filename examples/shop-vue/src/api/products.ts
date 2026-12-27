import { request } from './client'
import type { Product } from './types'

export async function listProducts(search: string): Promise<Product[]> {
  const query = search === '' ? '' : `?${new URLSearchParams({ q: search })}`
  return (await request<{ products: Product[] }>('GET', `/products${query}`)).products
}

export async function getProduct(slug: string): Promise<Product> {
  return (await request<{ product: Product }>('GET', `/products/${encodeURIComponent(slug)}`))
    .product
}
