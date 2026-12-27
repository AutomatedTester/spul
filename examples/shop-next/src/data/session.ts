import "server-only";

import { cookies } from "next/headers";
import { z } from "zod";

const BASKET = "basket";
const PLACED = "placed";
const YEAR = 365 * 24 * 60 * 60;

/** For HTTPS only, unless the shop is served at an address that is not. */
const base = () =>
  ({
    path: "/",
    sameSite: "lax",
    secure: !process.env.SITE_URL?.startsWith("http://"),
  }) as const;

/** The basket this browser holds, which may have been paid for since. */
export async function getBasketId() {
  const value = (await cookies()).get(BASKET)?.value;
  return z.uuid().safeParse(value).data;
}

export async function rememberBasket(id: string) {
  (await cookies()).set(BASKET, id, {
    ...base(),
    httpOnly: true,
    maxAge: YEAR,
  });
}

/** Ends the basket, and has its order's page say thank you once. */
export async function rememberOrder(number: number) {
  const jar = await cookies();
  jar.delete(BASKET);
  // The page itself clears it once it has said so, so scripts can reach it.
  jar.set(PLACED, String(number), { ...base(), maxAge: 5 * 60 });
}

export async function hasJustPlaced(number: number) {
  return (await cookies()).get(PLACED)?.value === String(number);
}
