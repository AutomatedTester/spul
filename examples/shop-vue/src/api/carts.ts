import { request } from './client'
import type { Card, Cart, Delivery, Order } from './types'

type CartReply = { cart: Cart }

export async function createCart(): Promise<Cart> {
  return (await request<CartReply>('POST', '/carts')).cart
}

export async function getCart(id: string): Promise<Cart> {
  return (await request<CartReply>('GET', `/carts/${id}`)).cart
}

/** Adds to whatever the cart already holds of `sku`. */
export async function addItem(id: string, sku: string, quantity: number): Promise<Cart> {
  return (await request<CartReply>('POST', `/carts/${id}/items`, { sku, quantity })).cart
}

/** Sets how many of `sku` the cart holds. None takes its line away. */
export async function setQuantity(id: string, sku: string, quantity: number): Promise<Cart> {
  const path = `/carts/${id}/items/${encodeURIComponent(sku)}`
  return (await request<CartReply>('PUT', path, { quantity })).cart
}

export async function applyCode(id: string, code: string): Promise<Cart> {
  return (await request<CartReply>('PUT', `/carts/${id}/code`, { code })).cart
}

export async function removeCode(id: string): Promise<Cart> {
  return (await request<CartReply>('DELETE', `/carts/${id}/code`)).cart
}

export async function listCards(): Promise<Card[]> {
  return (await request<{ cards: Card[] }>('GET', '/cards')).cards
}

export async function checkOut(id: string, card: number, delivery: Delivery): Promise<Order> {
  return (await request<{ order: Order }>('POST', `/carts/${id}/checkout`, { card, delivery }))
    .order
}
