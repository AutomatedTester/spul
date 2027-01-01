// Makes the indexes that the models declare, and drops those they no longer do.
import mongoose from "mongoose";
import { ReturnModel } from "./returns/model.ts";

await mongoose.connect(process.env.MONGODB_URI!);
await ReturnModel.syncIndexes();
await mongoose.disconnect();
