import { z } from "zod";

import { text } from "./text";

const POSTCODE = /^([A-Z]{1,2}\d[A-Z\d]?) ?(\d[A-Z]{2})$/;

const required = (message: string) =>
  text.min(1, message).max(200, "That is too long.");

export const checkoutSchema = z.object({
  name: required("Enter your full name."),
  address: required("Enter your address."),
  town: required("Enter your town or city."),
  postcode: text
    .toUpperCase()
    .min(1, { error: "Enter your postcode.", abort: true })
    .regex(POSTCODE, "Enter a full UK postcode, such as EH1 1YZ.")
    .transform((postcode) => postcode.replace(POSTCODE, "$1 $2")),
  card: z.coerce
    .number({ error: "Choose a card." })
    .int()
    .positive("Choose a card."),
  /** What the button said, so nobody pays a total they have not seen. */
  total: z.coerce.number().int(),
});

export type Delivery = Pick<
  z.infer<typeof checkoutSchema>,
  "name" | "address" | "town" | "postcode"
>;
