import { z } from 'zod'

const POSTCODE = /^[A-Z]{1,2}\d[A-Z\d]? ?\d[A-Z]{2}$/

const filledIn = (message: string) => z.string().trim().min(1, { error: message, abort: true }).max(200, 'Use 200 characters or fewer.')

/** The checkout form. The page and the server both check it with this. */
export const checkoutSchema = z.object({
  name: filledIn('Enter your full name.'),
  address: filledIn('Enter your address.'),
  town: filledIn('Enter your town or city.'),
  postcode: filledIn('Enter your postcode.')
    .toUpperCase()
    .regex(POSTCODE, 'Enter a full UK postcode, such as EH1 1YZ.')
    .transform(postcode => postcode.replace(/ ?(.{3})$/, ' $1')),
  cardId: z.int({ error: 'Choose a card.' }),
  /** What the button said, so that nobody pays more than they were shown. */
  totalCents: z.int(),
})

export type Checkout = z.output<typeof checkoutSchema>
