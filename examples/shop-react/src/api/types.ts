export interface Product {
  sku: string
  name: string
  unit_cents: number
  slug: string
  description: string
}

export interface QuoteLine {
  sku: string
  name: string
  quantity: number
  unit_cents: number
  line_cents: number
}

export interface Quote {
  lines: QuoteLine[]
  subtotal_cents: number
  discount: { code: string; percent: number; cents: number } | null
  tax_cents: number
  total_cents: number
}

export interface Basket {
  id: number
  code: string | null
  /** Why the code takes nothing off at the moment, when it does not. */
  code_refused: { error: string; [detail: string]: unknown } | null
  quote: Quote
}

export interface Card {
  id: number
  brand: string
  last4: string
  expiry: string
  expired: boolean
}

export interface Delivery {
  name: string
  address: string
  town: string
  postcode: string
}

export interface Order extends Quote {
  number: number
  placed_at: string
  card: { brand: string; last4: string }
  delivery: Delivery | null
  email: { to: string; status: 'queued' | 'sent' | 'failed' }
}

export type OrderSummary = Pick<Order, 'number' | 'placed_at' | 'total_cents'>
