"use server";

import { refresh } from "next/cache";
import { redirect } from "next/navigation";
import { z } from "zod";

import { placeOrder, type PlaceOrderResult } from "@/data/orders";
import { getBasketId, rememberOrder } from "@/data/session";
import { checkoutSchema } from "@/lib/checkout-schema";

export interface CheckoutState {
  values?: Record<string, string>;
  errors?: Partial<Record<keyof z.infer<typeof checkoutSchema>, string[]>>;
  /** Why the order was not placed, when it is not one of the fields. */
  problem?: string;
}

const CHANGED = "Your basket has changed. Check the new total before you pay.";
const GONE = "Your basket is empty. It may have been paid for in another tab.";

export async function pay(
  _: CheckoutState,
  form: FormData,
): Promise<CheckoutState> {
  const values: Record<string, string> = {};
  for (const [name, value] of form) {
    if (typeof value === "string") values[name] = value;
  }

  const input = checkoutSchema.safeParse(values);
  if (!input.success) {
    return { values, errors: z.flattenError(input.error).fieldErrors };
  }
  const { card, total, ...delivery } = input.data;

  const basketId = await getBasketId();
  if (!basketId) return { values, problem: GONE };

  let result: PlaceOrderResult;
  try {
    result = await placeOrder({ basketId, cardId: card, total, delivery });
  } catch (error) {
    // Paying again is safe, and the form keeps what was typed.
    console.error("The order was not placed:", error);
    return { values, problem: "Something went wrong. Try again in a moment." };
  }

  switch (result.status) {
    case "placed":
      await rememberOrder(result.number);
      redirect(`/orders/${result.number}`);
    case "no-basket":
      return { values, problem: GONE };
    case "changed":
      refresh();
      return { values, problem: CHANGED };
    case "no-card":
      return { values, errors: { card: ["Choose a card."] } };
    case "expired":
      return {
        values,
        problem: `Your ${result.card.name} expired in ${result.card.expiry}. Choose another card.`,
      };
  }
}
