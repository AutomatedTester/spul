import { http, HttpResponse, type DefaultBodyType } from 'msw'
import { setupServer } from 'msw/node'
import type { Card, Cart, Delivery, Order, Product, Quote } from '@/api/types'

/** The services behind the shop, as far as its pages can tell. Kept in memory. */

const PRODUCTS: Product[] = [
  {
    sku: 'BEANS-250',
    slug: 'house-blend-beans',
    name: 'House blend beans, 250 g',
    description: 'Chocolate and hazelnut, roasted in small batches every Tuesday.',
    unit_cents: 850,
  },
  {
    sku: 'MUG',
    slug: 'enamel-mug',
    name: 'Enamel mug',
    description: 'Holds 350 ml, survives a campfire, and chips with character.',
    unit_cents: 1200,
  },
]

const CARDS: Card[] = [
  { id: 1, brand: 'Visa', last4: '4242', expiry: '12/2030', expired: false },
  { id: 3, brand: 'Visa', last4: '0005', expiry: '11/2025', expired: true },
]

interface HeldCart {
  code: string | null
  items: Map<string, number>
  order?: number
}

let carts: Map<number, HeldCart>
let orders: Order[]
let lastId = 0
const newId = () => (lastId += 1)

function quote(items: Map<string, number>, code: string | null): Quote {
  const lines = [...items].map(([sku, quantity]) => {
    const { name, unit_cents } = PRODUCTS.find((product) => product.sku === sku)!
    return { sku, name, quantity, unit_cents, line_cents: unit_cents * quantity }
  })
  const subtotal_cents = lines.reduce((sum, line) => sum + line.line_cents, 0)
  const discount =
    code === 'WELCOME10' ? { code, percent: 10, cents: Math.round(subtotal_cents / 10) } : null
  const net = subtotal_cents - (discount?.cents ?? 0)
  const tax_cents = Math.round(net / 5)
  return { lines, subtotal_cents, discount, tax_cents, total_cents: net + tax_cents }
}

function view(id: number): Cart {
  const cart = carts.get(id)!
  const plain = quote(cart.items, null)
  const refused = cart.code === 'BULK' && plain.subtotal_cents < 5000
  return {
    id,
    code: cart.code,
    code_refused: refused
      ? { error: 'code_needs_more', code: 'BULK', min_subtotal_cents: 5000 }
      : null,
    quote: quote(cart.items, cart.code),
  }
}

export const api = {
  reset() {
    carts = new Map()
    orders = []
  },
  /** Leaves a cart as an earlier visit would have, and gives its id. */
  cart(items: Record<string, number>, code: string | null = null): number {
    const id = newId()
    carts.set(id, { code, items: new Map(Object.entries(items)) })
    localStorage.setItem('fieldcup:cart', String(id))
    return id
  },
  /** Pays for a cart as another tab would. */
  pay(id: number, delivery: Delivery | null = null, card: Card = CARDS[0]!): Order {
    const cart = carts.get(id)!
    const order: Order = {
      number: 1001 + orders.length,
      placed_at: '2026-01-01T09:00:00.000Z',
      ...quote(cart.items, cart.code),
      card: { brand: card.brand, last4: card.last4 },
      email: { to: 'sam@example.com', status: 'queued' },
      delivery,
    }
    cart.order = order.number
    orders.unshift(order)
    return order
  },
  get orders(): readonly Order[] {
    return orders
  },
  receiptsSent() {
    for (const order of orders) order.email.status = 'sent'
  },
  forgetCarts() {
    carts.clear()
  },
}

const refuse = (status: number, error: string, details: object = {}) =>
  HttpResponse.json({ error, ...details }, { status })

/** Answers from an open cart, or refuses as the API does. */
function withCart(
  id: unknown,
  answer: (cart: HeldCart, id: number) => HttpResponse<DefaultBodyType>,
) {
  const cart = carts.get(Number(id))
  if (!cart) return refuse(404, 'unknown_cart')
  if (cart.order !== undefined) return refuse(409, 'cart_closed', { order: cart.order })
  return answer(cart, Number(id))
}

const badQuantity = () => refuse(422, 'bad_quantity')

export const server = setupServer(
  http.get('/api/products', ({ request }) => {
    const words = (new URL(request.url).searchParams.get('q') ?? '').toLowerCase().split(/\s+/)
    const products = PRODUCTS.filter(({ name, description }) =>
      words.every((word) => `${name} ${description}`.toLowerCase().includes(word)),
    )
    return HttpResponse.json({ products })
  }),
  http.get('/api/products/:slug', ({ params }) => {
    const product = PRODUCTS.find(({ slug }) => slug === params.slug)
    return product ? HttpResponse.json({ product }) : refuse(404, 'unknown_product')
  }),
  http.post('/api/carts', () => {
    const id = newId()
    carts.set(id, { code: null, items: new Map() })
    return HttpResponse.json({ cart: view(id) }, { status: 201 })
  }),
  http.get('/api/carts/:id', ({ params }) => {
    const id = Number(params.id)
    return carts.has(id) ? HttpResponse.json({ cart: view(id) }) : refuse(404, 'unknown_cart')
  }),
  http.post('/api/carts/:id/items', async ({ params, request }) => {
    const { sku, quantity } = (await request.json()) as { sku: string; quantity: number }
    return withCart(params.id, (cart, id) => {
      const total = (cart.items.get(sku) ?? 0) + quantity
      if (total > 99) return badQuantity()
      cart.items.set(sku, total)
      return HttpResponse.json({ cart: view(id) })
    })
  }),
  http.put('/api/carts/:id/items/:sku', async ({ params, request }) => {
    const { quantity } = (await request.json()) as { quantity: number }
    return withCart(params.id, (cart, id) => {
      if (quantity > 99) return badQuantity()
      if (quantity === 0) cart.items.delete(String(params.sku))
      else cart.items.set(String(params.sku), quantity)
      return HttpResponse.json({ cart: view(id) })
    })
  }),
  http.put('/api/carts/:id/code', async ({ params, request }) => {
    const { code } = (await request.json()) as { code: string }
    return withCart(params.id, (cart, id) => {
      const subtotal = quote(cart.items, null).subtotal_cents
      if (code !== 'WELCOME10' && code !== 'BULK') return refuse(422, 'unknown_code', { code })
      if (code === 'BULK' && subtotal < 5000) {
        return refuse(422, 'code_needs_more', { code, min_subtotal_cents: 5000 })
      }
      cart.code = code
      return HttpResponse.json({ cart: view(id) })
    })
  }),
  http.delete('/api/carts/:id/code', ({ params }) =>
    withCart(params.id, (cart, id) => {
      cart.code = null
      return HttpResponse.json({ cart: view(id) })
    }),
  ),
  http.get('/api/cards', () => HttpResponse.json({ cards: CARDS })),
  http.post('/api/carts/:id/checkout', async ({ params, request }) => {
    const body = (await request.json()) as { card: number; delivery: Delivery }
    return withCart(params.id, (cart, id) => {
      const card = CARDS.find((card) => card.id === body.card)!
      if (cart.items.size === 0) return refuse(409, 'cart_empty')
      if (card.expired) return refuse(402, 'card_expired', { card })
      return HttpResponse.json({ order: api.pay(id, body.delivery, card) }, { status: 201 })
    })
  }),
  http.get('/api/orders', () =>
    HttpResponse.json({
      orders: orders.map(({ number, placed_at, total_cents }) => ({
        number,
        placed_at,
        total_cents,
      })),
    }),
  ),
  http.get('/api/orders/:number', ({ params }) => {
    const order = orders.find(({ number }) => number === Number(params.number))
    return order ? HttpResponse.json({ order }) : refuse(404, 'unknown_order')
  }),
)
