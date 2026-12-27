// The shop's API, in memory: enough of it to use the pages. A test that needs
// it to answer otherwise replaces a handler with server.use().
import { http, HttpResponse } from 'msw'
import { setupServer } from 'msw/node'
import type { Basket, Card, Delivery, Order, Product } from '../api/types'

export const mug: Product = {
  sku: 'MUG',
  name: 'Enamel mug',
  unit_cents: 1200,
  slug: 'enamel-mug',
  description: 'Holds 350 ml, survives a campfire, and chips with character.',
}

export const beans: Product = {
  sku: 'BEANS-250',
  name: 'House blend beans, 250 g',
  unit_cents: 850,
  slug: 'house-blend-beans',
  description: 'Chocolate and hazelnut, roasted in small batches every Tuesday.',
}

const products = [beans, mug]

const cards: Card[] = [
  { id: 1, brand: 'Visa', last4: '4242', expiry: '12/2030', expired: false },
  { id: 3, brand: 'Visa', last4: '0005', expiry: '11/2025', expired: true },
]

interface StoredBasket {
  id: number
  code: string | null
  lines: Map<string, number>
  order?: number
}

export const shop = { baskets: [] as StoredBasket[], orders: [] as Order[] }

export function resetShop(): void {
  shop.baskets = []
  shop.orders = []
}

function view({ id, code, lines }: StoredBasket): Basket {
  const priced = [...lines].map(([sku, quantity]) => {
    const { name, unit_cents } = products.find((product) => product.sku === sku)!
    return { sku, name, quantity, unit_cents, line_cents: unit_cents * quantity }
  })
  const subtotal_cents = priced.reduce((sum, line) => sum + line.line_cents, 0)
  const discount = code === null ? null : { code, percent: 10, cents: Math.round(subtotal_cents / 10) }
  const taxable = subtotal_cents - (discount?.cents ?? 0)
  const tax_cents = Math.round(taxable / 5)
  return {
    id,
    code,
    code_refused: null,
    quote: { lines: priced, subtotal_cents, discount, tax_cents, total_cents: taxable + tax_cents },
  }
}

const refuse = (status: number, error: string, details = {}) => HttpResponse.json({ error, ...details }, { status })

/** Answers with the basket once `change` has been made to it. */
function changed(id: unknown, change: (basket: StoredBasket) => Response | void): Response {
  const basket = shop.baskets.find((basket) => basket.id === Number(id))
  if (!basket) return refuse(404, 'unknown_cart')
  if (basket.order !== undefined) return refuse(409, 'cart_closed', { order: basket.order })
  return change(basket) ?? HttpResponse.json({ cart: view(basket) })
}

export const server = setupServer(
  http.get('/api/products', ({ request }) => {
    const words = (new URL(request.url).searchParams.get('q') ?? '').toLowerCase().split(' ')
    const found = products.filter((p) => words.every((word) => `${p.name} ${p.description}`.toLowerCase().includes(word)))
    return HttpResponse.json({ products: found })
  }),
  http.get('/api/products/:slug', ({ params }) => {
    const product = products.find((product) => product.slug === params.slug)
    return product ? HttpResponse.json({ product }) : refuse(404, 'unknown_product', { slug: params.slug })
  }),
  http.post('/api/carts', () => {
    const basket: StoredBasket = { id: shop.baskets.length + 1, code: null, lines: new Map() }
    shop.baskets.push(basket)
    return HttpResponse.json({ cart: view(basket) }, { status: 201 })
  }),
  http.get('/api/carts/:id', ({ params }) => {
    const basket = shop.baskets.find((basket) => basket.id === Number(params.id))
    return basket ? HttpResponse.json({ cart: view(basket) }) : refuse(404, 'unknown_cart')
  }),
  http.post<{ id: string }, { sku: string; quantity: number }>('/api/carts/:id/items', async ({ params, request }) => {
    const { sku, quantity } = await request.json()
    return changed(params.id, ({ lines }) => {
      const total = (lines.get(sku) ?? 0) + quantity
      if (total > 99) return refuse(422, 'bad_quantity')
      lines.set(sku, total)
    })
  }),
  http.put<{ id: string; sku: string }, { quantity: number }>('/api/carts/:id/items/:sku', async ({ params, request }) => {
    const { quantity } = await request.json()
    return changed(params.id, ({ lines }) => {
      if (quantity === 0) lines.delete(params.sku)
      else lines.set(params.sku, quantity)
    })
  }),
  http.put<{ id: string }, { code: string }>('/api/carts/:id/code', async ({ params, request }) => {
    const code = (await request.json()).code.trim().toUpperCase()
    return changed(params.id, (basket) => {
      if (code === '') return refuse(422, 'bad_code')
      if (code === 'BULK') return refuse(422, 'code_needs_more', { code, min_subtotal_cents: 5000 })
      if (code !== 'WELCOME10') return refuse(422, 'unknown_code', { code })
      basket.code = code
    })
  }),
  http.delete('/api/carts/:id/code', ({ params }) =>
    changed(params.id, (basket) => {
      basket.code = null
    }),
  ),
  http.get('/api/cards', () => HttpResponse.json({ cards })),
  http.post<{ id: string }, { card: number; delivery: Delivery }>('/api/carts/:id/checkout', async ({ params, request }) => {
    const { card: cardId, delivery } = await request.json()
    return changed(params.id, (basket) => {
      const { brand, last4, expiry, expired } = cards.find((card) => card.id === cardId)!
      if (expired) return refuse(402, 'card_expired', { card: { brand, last4, expiry } })
      const order: Order = {
        number: 1001 + shop.orders.length,
        placed_at: '2026-01-01T09:00:00.000Z',
        ...view(basket).quote,
        card: { brand, last4 },
        delivery,
        email: { to: 'sam@example.com', status: 'queued' },
      }
      shop.orders.unshift(order)
      basket.order = order.number
      return HttpResponse.json({ order }, { status: 201 })
    })
  }),
  http.get('/api/orders', () => HttpResponse.json({ orders: shop.orders })),
  http.get('/api/orders/:number', ({ params }) => {
    const order = shop.orders.find((order) => order.number === Number(params.number))
    return order ? HttpResponse.json({ order }) : refuse(404, 'unknown_order')
  }),
)
