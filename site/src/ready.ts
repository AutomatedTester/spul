// Says whether the site may go live: not while it says something that is not
// true yet. `npm run ready`, before it is put online.
import { statements } from "./lib/home.ts";

const early = statements.filter(({ awaits }) => awaits !== undefined);
for (const { says, awaits } of early) console.error(`"${says}" awaits ${awaits}`);
if (early.length > 0) process.exitCode = 1;
