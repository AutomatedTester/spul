// What a worker thread made from text loads in place of the probe
// (`installWorkers` in outside.ts).

import { syncBuiltinESMExports } from "node:module";
import { installOutside, outsideOf, tellMain } from "./outside.ts";

const outside = outsideOf(process.env);
if (outside) {
  installOutside(outside, tellMain());
  syncBuiltinESMExports();
}
