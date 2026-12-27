import { required, schema, SchemaPath, validate } from '@angular/forms/signals';
import { Delivery } from '../basket/basket';

const POSTCODE = /^[A-Z]{1,2}\d[A-Z\d]?\s*\d[A-Z]{2}$/i;

const MISSING: Record<keyof Delivery, string> = {
  name: 'Enter your full name.',
  address: 'Enter your address.',
  town: 'Enter your town or city.',
  postcode: 'Enter your postcode.',
};

export const BAD_POSTCODE = 'Enter a full UK postcode, such as EH1 1YZ.';

/** What is wrong with one field of a delivery, if anything. */
export function problemWith(field: keyof Delivery, value: string): string | undefined {
  if (value.trim() === '') return MISSING[field];
  return field === 'postcode' && !POSTCODE.test(value.trim()) ? BAD_POSTCODE : undefined;
}

export const deliverySchema = schema<Delivery>((delivery) => {
  const check = (path: SchemaPath<string>, field: keyof Delivery) => {
    required(path, { message: MISSING[field] });
    validate(path, ({ value }) => {
      const message = value() === '' ? undefined : problemWith(field, value());
      return message ? { kind: 'delivery', message } : undefined;
    });
  };
  check(delivery.name, 'name');
  check(delivery.address, 'address');
  check(delivery.town, 'town');
  check(delivery.postcode, 'postcode');
});
