import { z } from "zod";

// The numbers are Postgres integers, and its text holds no NUL.
const Int = z.int().positive().max(2_147_483_647);

export const NewReturn = z.strictObject({
  order: Int,
  email: z.email(),
  reason: z.enum(["damaged", "unwanted", "wrong_item"]),
  items: z
    .array(z.strictObject({ sku: z.string().regex(/^[^\0]+$/), quantity: z.int().min(1).max(99) }))
    .min(1)
    .refine((items) => new Set(items.map((item) => item.sku)).size === items.length, "Each product can be listed once."),
});
export type NewReturn = z.infer<typeof NewReturn>;

export const ReturnId = z.coerce.number().int();
export const ReturnQuery = z.object({ order: z.coerce.number().pipe(Int).optional() });

export interface Return extends NewReturn {
  id: number;
  status: "label_pending" | "awaiting_parcel" | "received";
  label_url: string | null;
  created_at: Date;
  received_at: Date | null;
}
