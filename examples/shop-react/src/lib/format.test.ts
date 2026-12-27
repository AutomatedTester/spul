import { expect, test } from 'vitest'
import { formatDate, formatMoney } from './format'

test.each([
  [0, '£0.00'],
  [5, '£0.05'],
  [123450, '£1,234.50'],
])('%i pence is read as %s', (pence, text) => {
  expect(formatMoney(pence)).toBe(text)
})

test('a date is the one in UTC, wherever the browser is', () => {
  expect(formatDate('2026-01-01T00:30:00.000Z')).toBe('1 January 2026')
  expect(formatDate('2026-01-01T23:30:00.000Z')).toBe('1 January 2026')
})
