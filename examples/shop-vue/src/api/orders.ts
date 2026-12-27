import { request } from './client'
import type { Order, OrderListing } from './types'

export async function listOrders(): Promise<OrderListing[]> {
  return (await request<{ orders: OrderListing[] }>('GET', '/orders')).orders
}

export async function getOrder(number: string): Promise<Order> {
  return (await request<{ order: Order }>('GET', `/orders/${number}`)).order
}
