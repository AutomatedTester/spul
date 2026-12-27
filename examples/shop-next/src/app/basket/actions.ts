"use server";

import { refresh } from "next/cache";
import { z } from "zod";

import * as basket from "@/data/basket";
import { getProduct } from "@/data/catalogue";
import { getBasketId, rememberBasket } from "@/data/session";
import { money } from "@/lib/format";
import { text } from "@/lib/text";

export interface AddState {
  added?: string;
  problem?: string;
  /** What was typed, when it was refused. */
  quantity?: string;
}

const addition = z.object({
  slug: z.string(),
  quantity: z.coerce.number().int().min(1).max(basket.MAX_QUANTITY),
});

export async function addToBasket(
  _: AddState,
  form: FormData,
): Promise<AddState> {
  const typed = String(form.get("quantity") ?? "");
  const input = addition.safeParse(Object.fromEntries(form));
  if (!input.success) {
    return { quantity: typed, problem: "Choose a quantity from 1 to 99." };
  }
  const { slug, quantity } = input.data;
  const product = await getProduct(slug);
  if (!product) return { problem: "That is no longer in the catalogue." };

  const id = await getBasketId();
  const line = await basket.addItem(id, product.id, quantity);
  if (line.basketId !== id) await rememberBasket(line.basketId);
  refresh();
  if (line.added === 0) {
    return {
      quantity: typed,
      problem: `Your basket has ${basket.MAX_QUANTITY} × ${product.name}, which is as many as it can hold.`,
    };
  }
  const added = `Added ${line.added} × ${product.name} to your basket.`;
  return {
    added:
      line.added < quantity
        ? `${added} It holds ${basket.MAX_QUANTITY} at most.`
        : added,
  };
}

export async function changeQuantity(productId: number, change: 1 | -1) {
  const id = await getBasketId();
  const input = z
    .tuple([z.int32().positive(), z.literal([1, -1])])
    .parse([productId, change]);
  if (id) await basket.changeQuantity(id, ...input);
  refresh();
}

export async function removeItem(productId: number) {
  const id = await getBasketId();
  if (id) await basket.removeItem(id, z.int32().positive().parse(productId));
  refresh();
}

export interface DiscountState {
  code?: string;
  problem?: string;
}

export async function applyDiscount(
  _: DiscountState,
  form: FormData,
): Promise<DiscountState> {
  const code = text.toUpperCase().safeParse(form.get("code")).data;
  if (!code) return { problem: "Enter a discount code." };

  const id = await getBasketId();
  if (!id) {
    refresh();
    return {};
  }
  const result = await basket.applyDiscount(id, code);
  switch (result.status) {
    case "unknown":
      return { code, problem: `${code} is not a discount code.` };
    case "needs":
      return {
        code,
        problem: `${code} needs a subtotal of ${money(result.minimumSubtotal)} or more.`,
      };
    case "no-basket":
    case "applied":
      refresh();
      return {};
  }
}

export async function removeDiscount() {
  const id = await getBasketId();
  if (id) await basket.removeDiscount(id);
  refresh();
}
