import { model, Schema } from "mongoose";
import type { Return } from "./schema.ts";

/** A return as it is stored: its number is its `_id`. */
export type Stored = Omit<Return, "id"> & { _id: number };

const schema = new Schema<Stored>(
  {
    _id: { type: Number, required: true },
    order: { type: Number, required: true },
    email: { type: String, required: true },
    reason: { type: String, required: true, enum: ["damaged", "unwanted", "wrong_item"] },
    items: [{ _id: false, sku: { type: String, required: true }, quantity: { type: Number, required: true, min: 1 } }],
    status: { type: String, required: true, enum: ["label_pending", "awaiting_parcel", "received"], default: "label_pending" },
    label_url: { type: String, default: null },
    created_at: { type: Date, required: true, default: Date.now },
    received_at: { type: Date, default: null },
  },
  // The indexes are made by `npm run migrate`, before a new version starts.
  { autoIndex: false, versionKey: false },
);
// An order has one return under way at a time.
schema.index({ order: 1 }, { name: "open_order", unique: true, partialFilterExpression: { status: { $in: ["label_pending", "awaiting_parcel"] } } });
schema.index({ order: 1, _id: -1 });

export const ReturnModel = model<Stored>("Return", schema, "returns");

/** The last number that each kind of thing was given. */
export const CounterModel = model("Counter", new Schema({ _id: String, last: { type: Number, default: 0 } }, { versionKey: false }), "counters");
