import { screen, waitFor, within } from '@testing-library/vue'
import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { answers, asked, basketOf, closeShop, open, ORDER, refusal, resetServer } from './shop'

beforeEach(resetServer)
afterEach(closeShop)

const button = (name: string) => screen.getByRole('button', { name })
/** Goes where a link leads: Nuxt's test utilities make links that only say where. */
const follow = async (name: string) =>
  navigateTo((await screen.findByRole('link', { name })).getAttribute('href'))
const down = () => refusal(500, {})

describe('the catalogue', () => {
  it('links to each product, with its price', async () => {
    await open('/')
    const products = within(await screen.findByRole('list', { name: 'Products' }))
    expect(products.getByRole('link', { name: 'Enamel mug' }).getAttribute('href')).toBe('/products/enamel-mug')
    expect(products.getByText('£12.00')).toBeTruthy()
  })

  it('shows that a search is on its way', async () => {
    const user = await open('/')
    const answer = Promise.withResolvers<unknown>()
    answers.products = () => answer.promise
    await user.type(await screen.findByRole('searchbox'), 'mug')
    await user.click(button('Search'))
    await waitFor(() => expect(document.querySelector('[aria-busy="true"]')).toBeTruthy())
    expect(screen.queryByRole('list', { name: 'Products' })).toBeNull()
    answer.resolve([])
    expect(await screen.findByText('No products match “mug”.')).toBeTruthy()
    expect(document.querySelector('[aria-busy="true"]')).toBeNull()
  })

  it('keeps what is searched for in the address', async () => {
    const user = await open('/')
    answers.products = []
    await user.type(await screen.findByRole('searchbox', { name: 'Search products' }), 'teapot')
    await user.click(button('Search'))
    expect(await screen.findByText('No products match “teapot”.')).toBeTruthy()
    expect(useRoute().fullPath).toBe('/?q=teapot')
  })

  it('can be tried again when the server cannot answer', async () => {
    const { products } = answers
    answers.products = down()
    const user = await open('/')
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('Something went wrong. Try again in a moment.')
    answers.products = products
    await user.click(button('Try again'))
    expect(await screen.findByRole('link', { name: 'Enamel mug' })).toBeTruthy()
  })
})

describe('a product', () => {
  it('goes in the basket, and the menu counts it without changing its name', async () => {
    answers.changed = basketOf(2)
    const user = await open('/products/enamel-mug')
    await user.click(await screen.findByRole('button', { name: 'Increment' }))
    await user.click(button('Add to basket'))
    expect(await screen.findByText('Added 2 × Enamel mug to your basket.')).toBeTruthy()
    expect(asked).toEqual([{ method: 'POST', path: '/api/basket/items', body: { sku: 'MUG', quantity: 2 } }])
    expect(screen.getByRole('link', { name: 'Basket' }).textContent).toContain('(2)')
  })

  it('needs a quantity', async () => {
    const user = await open('/products/enamel-mug')
    await user.clear(await screen.findByRole('spinbutton', { name: 'Quantity' }))
    await user.click(button('Add to basket'))
    expect(await screen.findByText('Choose a quantity from 1 to 99.')).toBeTruthy()
    expect(asked).toEqual([])
  })

  it('says when the basket cannot hold more of it', async () => {
    answers.changed = refusal(422, { reason: 'too_many' })
    const user = await open('/products/enamel-mug')
    await user.click(await screen.findByRole('button', { name: 'Add to basket' }))
    expect(await screen.findByText('A basket holds at most 99 of one product.')).toBeTruthy()
  })
})

describe('the basket', () => {
  it('is empty to begin with', async () => {
    await open('/basket')
    expect(await screen.findByText('Your basket is empty.')).toBeTruthy()
    expect(screen.queryByRole('link', { name: 'Check out' })).toBeNull()
  })

  it('names each line, and each row of its summary', async () => {
    answers.basket = basketOf(2, { code: 'WELCOME10', discount: { code: 'WELCOME10', percent: 10, cents: 240 }, vatCents: 432, totalCents: 2592 })
    await open('/basket')
    const line = within(await screen.findByRole('group', { name: 'Enamel mug' }))
    expect(line.getByText('2 × £12.00')).toBeTruthy()
    expect(line.getByText('£24.00')).toBeTruthy()
    const summary = within(screen.getByRole('table', { name: 'Order summary' }))
    expect(summary.getAllByRole('row').map(row => row.textContent?.trim())).toEqual([
      'Subtotal £24.00', 'Discount WELCOME10 (10%) −£2.40', 'VAT £4.32', 'Total £25.92',
    ])
    expect(screen.getByText('WELCOME10 applied.')).toBeTruthy()
    expect(button('Remove WELCOME10')).toBeTruthy()
  })

  it('sends quick taps one after another', async () => {
    answers.basket = basketOf(1)
    let quantity = 1
    // The first answer takes the longest.
    answers.changed = async () => {
      const changed = basketOf(quantity += 1)
      await new Promise(resolve => setTimeout(resolve, 240 - 60 * changed.lines[0]!.quantity))
      return changed
    }
    const user = await open('/basket')
    const more = await screen.findByRole('button', { name: 'One more' })
    await Promise.all([user.click(more), user.click(more), user.click(more)])
    expect(await screen.findByText('4 × £12.00')).toBeTruthy()
    expect(asked).toHaveLength(3)
  })

  it.each([
    ['', 'Enter a discount code.', undefined],
    ['nope', 'NOPE is not a discount code.', { reason: 'unknown_code', code: 'NOPE' }],
    ['BULK', 'BULK needs a subtotal of £50.00 or more.', { reason: 'code_needs_more', code: 'BULK', fromCents: 5000 }],
  ])('says why the code “%s” does not apply', async (code, message, problem) => {
    answers.basket = basketOf(1)
    answers.changed = problem && refusal(422, problem)
    const user = await open('/basket')
    const box = await screen.findByRole('textbox', { name: 'Discount code' })
    if (code) await user.type(box, code)
    await user.click(button('Apply'))
    expect(await screen.findByText(message)).toBeTruthy()
    expect(box.getAttribute('aria-invalid')).toBe('true')
  })

  it('keeps what it had when a change cannot be made, and forgets the failure at the next', async () => {
    answers.basket = basketOf(1)
    answers.changed = down()
    const user = await open('/basket')
    await user.click(await screen.findByRole('button', { name: 'Remove' }))
    expect(await screen.findByRole('alert')).toBeTruthy()
    expect(screen.getByText('1 × £12.00')).toBeTruthy()
    answers.changed = basketOf(2)
    await user.click(button('One more'))
    expect(await screen.findByText('2 × £12.00')).toBeTruthy()
    expect(screen.queryByRole('alert')).toBeNull()
  })
})

describe('checking out', () => {
  beforeEach(() => {
    answers.basket = basketOf(1)
  })

  async function fillIn(user: Awaited<ReturnType<typeof open>>, card = 'Visa ending 4242, expires 12/2030') {
    await user.type(await screen.findByRole('textbox', { name: 'Full name' }), 'Sam Taylor')
    await user.type(screen.getByRole('textbox', { name: 'Address' }), '12 Candlemaker Row')
    await user.type(screen.getByRole('textbox', { name: 'Town or city' }), 'Edinburgh')
    await user.type(screen.getByRole('textbox', { name: 'Postcode' }), 'eh1 2qe')
    await user.click(screen.getByRole('radio', { name: card }))
  }

  it('names each thing that is missing', async () => {
    const user = await open('/checkout')
    await user.click(await screen.findByRole('button', { name: 'Pay £14.40' }))
    for (const message of ['Enter your full name.', 'Enter your address.', 'Enter your town or city.', 'Enter your postcode.', 'Choose a card.']) {
      expect(await screen.findByText(message)).toBeTruthy()
    }
    expect(document.activeElement).toBe(screen.getByRole('textbox', { name: 'Full name' }))
    expect(asked).toEqual([])
    await user.type(screen.getByRole('textbox', { name: 'Full name' }), 'Sam')
    await user.tab()
    await waitFor(() => expect(screen.queryByText('Enter your full name.')).toBeNull())
  })

  it('pays once, thanks once, and empties the basket', async () => {
    const user = await open('/checkout')
    await fillIn(user)
    answers.paid = () => {
      answers.basket = basketOf(0)
      return { number: 1001 }
    }
    await user.dblClick(button('Pay £14.40'))
    expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeTruthy()
    expect(screen.getByText('Thank you. Your order is confirmed.')).toBeTruthy()
    expect(screen.getByText('Placed on 1 January 2026.')).toBeTruthy()
    expect(screen.getByText('Paid £14.40 with Visa ending 4242.')).toBeTruthy()
    expect(screen.getByText('A receipt is on its way to sam@example.com.')).toBeTruthy()
    expect(asked).toEqual([{
      method: 'POST',
      path: '/api/orders',
      body: { name: 'Sam Taylor', address: '12 Candlemaker Row', town: 'Edinburgh', postcode: 'EH1 2QE', cardId: 1, totalCents: 1440 },
    }])
    await waitFor(() => expect(screen.getByRole('link', { name: 'Basket' }).textContent).not.toContain('('))

    answers.orders = [ORDER]
    answers.order = { ...ORDER, receiptSent: true }
    await follow('Orders')
    await follow('Order 1001')
    expect(await screen.findByText('A receipt was sent to sam@example.com.')).toBeTruthy()
    expect(screen.queryByText('Thank you. Your order is confirmed.')).toBeNull()
  })

  it('says when a card has expired, and keeps what was typed', async () => {
    const user = await open('/checkout')
    await fillIn(user, 'Visa ending 0005, expired 11/2025')
    answers.paid = refusal(402, { reason: 'card_expired', card: 'Visa ending 0005', expiry: '11/2025' })
    await user.click(button('Pay £14.40'))
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toContain('Your Visa ending 0005 expired in 11/2025. Choose another card.')
    expect((screen.getByRole('textbox', { name: 'Full name' }) as HTMLInputElement).value).toBe('Sam Taylor')
  })

  it('shows the new total when another tab has changed the basket', async () => {
    const user = await open('/checkout')
    await fillIn(user)
    answers.basket = basketOf(2)
    answers.paid = refusal(409, { reason: 'total_changed' })
    await user.click(button('Pay £14.40'))
    expect((await screen.findByRole('alert')).textContent).toContain('Your basket has changed since this page was opened.')
    expect(button('Pay £28.80')).toBeTruthy()
  })

  it('leaves someone who has gone elsewhere where they are', async () => {
    const user = await open('/checkout')
    await fillIn(user)
    const answer = Promise.withResolvers<unknown>()
    answers.paid = () => answer.promise
    await user.click(button('Pay £14.40'))
    await navigateTo('/')
    await screen.findByRole('heading', { name: 'Catalogue' })
    answers.basket = basketOf(0)
    answer.resolve({ number: 1001 })
    await waitFor(() => expect(screen.getByRole('link', { name: 'Basket' }).textContent).not.toContain('('))
    expect(useRoute().path).toBe('/')
  })

  it('thanks for an order whose page had to be tried again', async () => {
    const user = await open('/checkout')
    await fillIn(user)
    answers.order = down()
    await user.click(button('Pay £14.40'))
    await screen.findByRole('button', { name: 'Try again' })
    answers.order = ORDER
    await user.click(button('Try again'))
    expect(await screen.findByText('Thank you. Your order is confirmed.')).toBeTruthy()
  })

  it('can be tried again when the payment does not get through', async () => {
    const user = await open('/checkout')
    await fillIn(user)
    answers.paid = down()
    await user.click(button('Pay £14.40'))
    expect(await screen.findByRole('alert')).toBeTruthy()
    answers.paid = { number: 1001 }
    await user.click(button('Pay £14.40'))
    expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeTruthy()
  })
})

describe('orders', () => {
  it('says when there are none', async () => {
    await open('/orders')
    expect(await screen.findByText('You have not ordered anything yet.')).toBeTruthy()
  })

  it('opens one from its address, without thanking for it', async () => {
    await open('/orders/1001')
    expect(await screen.findByRole('heading', { name: 'Order 1001' })).toBeTruthy()
    expect(screen.queryByText(/Thank you/)).toBeNull()
  })
})
