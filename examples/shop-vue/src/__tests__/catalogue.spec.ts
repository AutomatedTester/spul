import { screen, within } from '@testing-library/vue'
import { http, HttpResponse } from 'msw'
import { describe, expect, it } from 'vitest'
import { api, server } from './api'
import { open } from './open'

describe('the catalogue', () => {
  it('says that it is loading, then lists each product with its price', async () => {
    await open('/')
    expect(screen.getByRole('status')).toHaveTextContent('Loading…')
    const products = await screen.findByRole('list', { name: 'Products' })
    expect(
      within(products)
        .getAllByRole('link')
        .map((link) => link.textContent),
    ).toEqual(['House blend beans, 250 g', 'Enamel mug'])
    expect(within(products).getByText('£8.50')).toBeVisible()
    expect(screen.queryByText('Loading…')).not.toBeInTheDocument()
  })

  it('keeps what is searched for in the address', async () => {
    const { router, user } = await open('/')
    const box = screen.getByRole('searchbox', { name: 'Search products' })
    await user.type(box, 'campfire MUG')
    await user.click(screen.getByRole('button', { name: 'Search' }))
    await expect.poll(() => router.currentRoute.value.fullPath).toBe('/?q=campfire+MUG')
    expect(await screen.findByRole('link', { name: 'Enamel mug' })).toBeVisible()
    expect(screen.queryByRole('link', { name: /beans/ })).not.toBeInTheDocument()

    router.back()
    expect(await screen.findByRole('link', { name: /beans/ })).toBeVisible()
    expect(box).toHaveValue('')
  })

  it('says when a search finds nothing', async () => {
    await open('/?q=teapot')
    expect(await screen.findByText('No products match “teapot”.')).toBeVisible()
    expect(screen.getByRole('searchbox')).toHaveValue('teapot')
  })

  it('can be tried again when the shop cannot be reached', async () => {
    server.use(http.get('/api/products', () => HttpResponse.error(), { once: true }))
    const { user } = await open('/')
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Something went wrong. Try again in a moment.',
    )
    await user.click(screen.getByRole('button', { name: 'Try again' }))
    expect(await screen.findByRole('link', { name: 'Enamel mug' })).toBeVisible()
    expect(screen.queryByRole('alert')).not.toBeInTheDocument()
  })
})

describe('a product', () => {
  it('goes in the basket, and the menu counts it without changing its name', async () => {
    const { user } = await open('/products/enamel-mug')
    expect(await screen.findByRole('heading', { name: 'Enamel mug' })).toBeVisible()
    const quantity = screen.getByRole('spinbutton', { name: 'Quantity' })
    await user.clear(quantity)
    await user.type(quantity, '2')
    await user.click(screen.getByRole('button', { name: 'Add to basket' }))
    expect(await screen.findByText('Added 2 × Enamel mug to your basket.')).toHaveRole('status')
    const link = screen.getByRole('link', { name: 'Basket' })
    expect(within(link).getByText('2')).toBeVisible()
  })

  it.each(['', '0', '100', '1.5'])('is not added with a quantity of “%s”', async (typed) => {
    const { user } = await open('/products/enamel-mug')
    const quantity = await screen.findByRole('spinbutton', { name: 'Quantity' })
    await user.clear(quantity)
    if (typed) await user.type(quantity, typed)
    await user.click(screen.getByRole('button', { name: 'Add to basket' }))
    expect(screen.getByText('Choose a quantity from 1 to 99.')).toBeVisible()
    expect(quantity).toBeInvalid()
    expect(localStorage.getItem('fieldcup:cart')).toBeFalsy()
  })

  it('says when the basket cannot hold more of it', async () => {
    api.cart({ MUG: 99 })
    const { user } = await open('/products/enamel-mug')
    await user.click(await screen.findByRole('button', { name: 'Add to basket' }))
    expect(await screen.findByText('A basket holds at most 99 of one product.')).toBeVisible()
  })

  it('starts a new basket when the old one was paid for in another tab', async () => {
    const id = api.cart({ MUG: 1 })
    const { user } = await open('/products/house-blend-beans')
    const add = await screen.findByRole('button', { name: 'Add to basket' })
    api.pay(id)
    await user.click(add)
    await screen.findByText('Added 1 × House blend beans, 250 g to your basket.')
    await user.click(screen.getByRole('link', { name: 'Basket' }))
    expect(await screen.findByRole('group', { name: /beans/ })).toBeVisible()
    expect(screen.queryByRole('group', { name: 'Enamel mug' })).not.toBeInTheDocument()
  })

  it('is not found when the shop does not sell it', async () => {
    await open('/products/teapot')
    expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeVisible()
  })
})

it('an unknown page leads back to the catalogue', async () => {
  const { user } = await open('/no/such/page')
  expect(await screen.findByRole('heading', { name: 'Page not found' })).toBeVisible()
  await user.click(screen.getByRole('link', { name: 'Go to the catalogue' }))
  expect(await screen.findByRole('heading', { name: 'Catalogue' })).toBeVisible()
  expect(document.title).toBe('Catalogue · Fieldcup Coffee')
  expect(screen.getByRole('main')).toHaveFocus()
})
