import type { Delivery } from '@/api/types'

const POSTCODE = /^[A-Z]{1,2}\d[A-Z\d]? ?\d[A-Z]{2}$/i

const missing: Record<keyof Delivery, string> = {
  name: 'Enter your full name.',
  address: 'Enter your address.',
  town: 'Enter your town or city.',
  postcode: 'Enter your postcode.',
}

export const BAD_POSTCODE = 'Enter a full UK postcode, such as EH1 1YZ.'

/** What is wrong with one field of the delivery form, or true, as vee-validate wants it. */
export function checkDelivery(field: keyof Delivery, value: string | undefined): string | true {
  const text = value?.trim() ?? ''
  if (text === '') return missing[field]
  if (field === 'postcode' && !POSTCODE.test(text)) return BAD_POSTCODE
  return true
}
