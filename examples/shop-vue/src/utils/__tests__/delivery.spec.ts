import { expect, it } from 'vitest'
import { checkDelivery } from '../delivery'

it.each(['EH1 1YZ', 'eh12qe', 'M1 1AE', 'SW1A 1AA', ' B33 8TH '])('takes %s', (postcode) => {
  expect(checkDelivery('postcode', postcode)).toBe(true)
})

it.each(['EH1', 'EH1 1Y', '12345', 'EH1  1YZ', 'EH1 1YZ!'])('refuses %s', (postcode) => {
  expect(checkDelivery('postcode', postcode)).toBe('Enter a full UK postcode, such as EH1 1YZ.')
})

it('takes only spaces for nothing', () => {
  expect(checkDelivery('name', '  ')).toBe('Enter your full name.')
  expect(checkDelivery('postcode', undefined)).toBe('Enter your postcode.')
})
