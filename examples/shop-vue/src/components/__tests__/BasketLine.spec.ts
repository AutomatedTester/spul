import { userEvent } from '@testing-library/user-event'
import { render, screen, within } from '@testing-library/vue'
import { expect, it } from 'vitest'
import BasketLine from '../BasketLine.vue'

const line = { sku: 'MUG', name: 'Enamel mug', quantity: 2, unit_cents: 1200, line_cents: 2400 }

it('is a group named after its product, with what it costs', () => {
  render(BasketLine, { props: { line } })
  const group = within(screen.getByRole('group', { name: 'Enamel mug' }))
  expect(group.getByText('2 × £12.00')).toBeVisible()
  expect(group.getByText('£24.00')).toBeVisible()
})

it('asks for one more, one fewer, or none', async () => {
  const user = userEvent.setup()
  const { emitted } = render(BasketLine, { props: { line } })
  await user.click(screen.getByRole('button', { name: 'One more' }))
  await user.click(screen.getByRole('button', { name: 'One fewer' }))
  await user.click(screen.getByRole('button', { name: 'Remove' }))
  expect(emitted('change')).toEqual([[1], [-1]])
  expect(emitted('remove')).toHaveLength(1)
})

it('stops at 99', () => {
  render(BasketLine, { props: { line: { ...line, quantity: 99 } } })
  expect(screen.getByRole('button', { name: 'One more' })).toBeDisabled()
  expect(screen.getByRole('button', { name: 'One fewer' })).toBeEnabled()
})
