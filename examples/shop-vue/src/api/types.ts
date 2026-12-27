export interface Product {
  sku: string
  slug: string
  name: string
  description: string
  unit_cents: number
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

export interface CodeRefusal {
  error: string
  code?: string
  min_subtotal_cents?: number
}

export interface Cart {
  id: number
  code: string | null
  /** Why the cart's code takes nothing off, when it does not apply any more. */
  code_refused: CodeRefusal | null
  quote: Quote
}

export interface Card {
  id: number
  brand: string
  last4: string
  /** As MM/YYYY. */
  expiry: string
  expired: boolean
}

export interface Delivery {
  name: string
  address: string
  town: string
  postcode: string
}

export interface OrderListing {
  number: number
  placed_at: string
  total_cents: number
}

export interface Order extends Quote {
  number: number
  placed_at: string
  card: { brand: string; last4: string }
  email: { to: string; status: 'queued' | 'sent' | 'failed' }
  delivery: Delivery | null
}
