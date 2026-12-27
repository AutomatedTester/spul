import { mountSuspended, registerEndpoint } from '@nuxt/test-utils/runtime'
import { userEvent } from '@testing-library/user-event'
import { createError, readBody } from 'h3'
import App from '~/app.vue'
import type { Basket } from '~~/server/services/basket'

/** What the server answers, for a test to set. An error is thrown as one. */
export const answers = {
  products: [] as unknown,
  basket: undefined as unknown,
  cards: [] as unknown,
  orders: [] as unknown,
  order: undefined as unknown,
  changed: undefined as unknown,
  paid: undefined as unknown,
}

/** What the pages asked the server to change, in turn. */
export const asked: { method: string, path: string, body?: unknown }[] = []

export const refusal = (statusCode: number, data: object) => createError({ statusCode, data })

const MUG = { sku: 'MUG', name: 'Enamel mug', quantity: 1, unitCents: 1200 }

export function basketOf(quantity: number, rest: Partial<Basket> = {}): Basket {
  const subtotalCents = 1200 * quantity
  return {
    lines: quantity > 0 ? [{ ...MUG, quantity }] : [],
    code: null,
    codeProblem: null,
    subtotalCents,
    discount: null,
    vatCents: subtotalCents / 5,
    totalCents: subtotalCents * 1.2,
    ...rest,
  }
}

export const CARDS = [
  { id: 1, brand: 'Visa', last4: '4242', expiry: '12/2030', expired: false },
  { id: 3, brand: 'Visa', last4: '0005', expiry: '11/2025', expired: true },
]

export const ORDER = {
  number: 1001,
  placedAt: '2026-01-01T09:00:00.000Z',
  lines: [MUG],
  subtotalCents: 1200,
  discount: null,
  vatCents: 240,
  totalCents: 1440,
  card: { brand: 'Visa', last4: '4242' },
  delivery: { name: 'Sam Taylor', address: '12 Candlemaker Row', town: 'Edinburgh', postcode: 'EH1 2QE' },
  email: 'sam@example.com',
  receiptSent: false,
}

export function resetServer() {
  asked.length = 0
  Object.assign(answers, {
    products: [{ sku: 'MUG', slug: 'enamel-mug', name: 'Enamel mug', description: 'Survives a campfire.', unitCents: 1200 }],
    basket: basketOf(0),
    cards: CARDS,
    orders: [],
    order: ORDER,
    changed: undefined,
    paid: { number: 1001 },
  })
}

async function give(name: keyof typeof answers) {
  const answer = answers[name]
  const given = typeof answer === 'function' ? await answer() : answer
  if (given instanceof Error) throw given
  return given
}

registerEndpoint('/api/products', () => give('products'))
registerEndpoint('/api/products/enamel-mug', async () => (await give('products') as unknown[])[0])
registerEndpoint('/api/products/teapot', () => {
  throw refusal(404, { reason: 'unknown_product' })
})
registerEndpoint('/api/basket', () => give('basket'))
registerEndpoint('/api/cards', () => give('cards'))
registerEndpoint('/api/orders', () => give('orders'))
registerEndpoint('/api/orders/1001', () => give('order'))

function change(method: 'POST' | 'PUT' | 'PATCH' | 'DELETE', path: string, name: 'changed' | 'paid' = 'changed') {
  registerEndpoint(path, {
    method,
    handler: async (event) => {
      const body = method === 'DELETE' ? undefined : await readBody(event)
      asked.push(body === undefined ? { method, path } : { method, path, body })
      return give(name)
    },
  })
}
change('POST', '/api/basket/items')
change('PATCH', '/api/basket/items/MUG')
change('DELETE', '/api/basket/items/MUG')
change('PUT', '/api/basket/code')
change('DELETE', '/api/basket/code')
change('POST', '/api/orders', 'paid')

let mounted: Awaited<ReturnType<typeof mountSuspended>> | undefined

/** Opens the whole shop at an address, as a new tab does. */
export async function open(path: string) {
  mounted = await mountSuspended(App, { route: path, attachTo: document.body })
  return userEvent.setup()
}

export function closeShop() {
  mounted?.unmount()
  mounted = undefined
  clearNuxtData()
  clearNuxtState()
}
