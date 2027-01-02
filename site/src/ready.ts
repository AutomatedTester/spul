// Says whether the site may go live: not while it says something that is not
// true yet. `npm run ready`, before it is put online.
import { statements } from "./lib/home.ts";
import { early } from "./lib/ready.ts";

const waiting = await early(statements);
for (const line of waiting) console.error(line);
if (waiting.length > 0) process.exitCode = 1;
