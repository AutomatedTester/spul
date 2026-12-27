import { expect, test } from "vitest";
import { z } from "zod";

import { checkoutSchema } from "./checkout-schema";

const filledIn = {
  name: "Sam Taylor",
  address: "12 Candlemaker Row",
  town: "Edinburgh",
  postcode: "EH1 2QE",
  card: "1",
  total: "1020",
};

function errors(form: Partial<typeof filledIn>) {
  const { error } = checkoutSchema.safeParse(form);
  return error && z.flattenError(error).fieldErrors;
}

test("a form that is filled in passes", () => {
  expect(checkoutSchema.parse(filledIn)).toEqual({
    ...filledIn,
    card: 1,
    total: 1020,
  });
});

test("each thing left out is named", () => {
  const blank = { name: "", address: " ", town: "", postcode: "" };
  expect(errors({ ...blank, total: "1020" })).toEqual({
    name: ["Enter your full name."],
    address: ["Enter your address."],
    town: ["Enter your town or city."],
    postcode: ["Enter your postcode."],
    card: ["Choose a card."],
  });
});

test.each(["EH1", "1YZ", "12345", "EH1 1YZZ"])(
  "%s is not a postcode",
  (postcode) => {
    expect(errors({ ...filledIn, postcode })).toEqual({
      postcode: ["Enter a full UK postcode, such as EH1 1YZ."],
    });
  },
);

test.each([
  ["eh12qe", "EH1 2QE"],
  [" SW1A 1AA ", "SW1A 1AA"],
  ["m11ae", "M1 1AE"],
])("the postcode %s is kept as %s", (postcode, kept) => {
  expect(checkoutSchema.parse({ ...filledIn, postcode }).postcode).toBe(kept);
});

test("a null character, which Postgres refuses, is left out", () => {
  expect(checkoutSchema.parse({ ...filledIn, name: "Sam\0 Taylor" }).name).toBe(
    "Sam Taylor",
  );
});
