import { expect, it } from 'vitest'
import { checkoutSchema } from '../../shared/utils/checkout'

const good = { name: 'Sam Taylor', address: '12 Candlemaker Row', town: 'Edinburgh', postcode: 'EH1 2QE', cardId: 1, totalCents: 1020 }
const problems = (form: object) =>
  checkoutSchema.safeParse(form).error?.issues.map(issue => issue.message)

it('names each thing that is missing, once', () => {
  expect(problems({ name: ' ', address: '', town: '', postcode: '', cardId: undefined, totalCents: 0 })).toEqual([
    'Enter your full name.',
    'Enter your address.',
    'Enter your town or city.',
    'Enter your postcode.',
    'Choose a card.',
  ])
})

it.each(['EH1', 'EH1 1Y', '12345', 'EH1 1YZ!'])('refuses the postcode %s', (postcode) => {
  expect(problems({ ...good, postcode })).toEqual(['Enter a full UK postcode, such as EH1 1YZ.'])
})

it.each([['eh12qe', 'EH1 2QE'], [' M1 1AE ', 'M1 1AE'], ['SW1A1AA', 'SW1A 1AA']])('tidies %s', (typed, postcode) => {
  expect(checkoutSchema.parse({ ...good, postcode: typed })).toEqual({ ...good, postcode })
})
