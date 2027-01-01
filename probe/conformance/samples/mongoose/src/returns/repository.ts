import mongoose from "mongoose";
import { HttpError } from "../errors.ts";
import { CounterModel, ReturnModel, type Stored } from "./model.ts";
import type { NewReturn, Return } from "./schema.ts";

const DUPLICATE_KEY = 11000;

export interface Returns {
  create(asked: NewReturn): Promise<Return>;
  find(id: number): Promise<Return | undefined>;
  list(order?: number): Promise<Return[]>;
  labelled(id: number, labelUrl: string): Promise<void>;
  /** Marks a return as received, and says whether it was waiting to be. */
  received(id: number): Promise<boolean>;
}

const shown = ({ _id, ...stored }: Stored): Return => ({ id: _id, ...stored });

export class MongoReturns implements Returns {
  async create(asked: NewReturn): Promise<Return> {
    try {
      // A number is taken only by a return that is stored.
      return await mongoose.connection.transaction(async (session) => {
        const counter = await CounterModel.findOneAndUpdate({ _id: "returns" }, { $inc: { last: 1 } }, { session, upsert: true, returnDocument: "after" });
        const [created] = await ReturnModel.create([{ _id: counter!.last, ...asked }], { session });
        return shown(created!.toObject());
      });
    } catch (error) {
      if (error instanceof mongoose.mongo.MongoServerError && error.code === DUPLICATE_KEY) {
        throw new HttpError(409, "already_open", `Order ${asked.order} already has a return under way.`);
      }
      throw error;
    }
  }

  async find(id: number): Promise<Return | undefined> {
    const found = await ReturnModel.findById(id).lean<Stored>();
    return found ? shown(found) : undefined;
  }

  async list(order?: number): Promise<Return[]> {
    const found = await ReturnModel.find(order === undefined ? {} : { order }).sort({ _id: -1 }).limit(100).lean<Stored[]>();
    return found.map(shown);
  }

  async labelled(id: number, labelUrl: string): Promise<void> {
    await ReturnModel.updateOne({ _id: id, status: "label_pending" }, { label_url: labelUrl, status: "awaiting_parcel" });
  }

  async received(id: number): Promise<boolean> {
    const { matchedCount } = await ReturnModel.updateOne({ _id: id, status: "awaiting_parcel" }, { status: "received", received_at: new Date() });
    return matchedCount === 1;
  }
}
