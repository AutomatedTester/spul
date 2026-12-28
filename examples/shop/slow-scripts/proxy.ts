// A slow line for one of the shops: Spul runs this as a service in front of
// it (spul.toml), and a test opens the shop at this one's address. It passes
// every request on as it is and only holds the scripts back, on real time, so
// a page can be seen long before anything on it is live. The shop does not know.
import { createServer, request } from "node:http";
import { pipeline } from "node:stream";

/** How long each script is held. Spul passes them on one after the other, so a page's add up. */
const HELD_MS = 250;

// The shop's name in spul.toml, which this service's `env` there gives.
const name = process.env["SHOP"] ?? "";
const url = process.env[`SPUL_SERVICE_${name.toUpperCase().replaceAll("-", "_")}_URL`];
if (!url) throw new Error(`SHOP has to name a service in spul.toml, not "${name}"`);
const { hostname, port } = new URL(url);

createServer((asked, answer) => {
  const { method, url: path } = asked;
  // As any proxy does: a shop compares the name it was opened at with a form's origin.
  const headers = { ...asked.headers, "x-forwarded-host": asked.headers.host };
  const passed = request({ hostname, port, path, method, headers }, (got) => {
    const pass = () => {
      answer.writeHead(got.statusCode!, got.rawHeaders);
      // Ends the answer short if the shop does, so nobody waits for the rest.
      pipeline(got, answer, () => {});
    };
    if (/javascript/.test(got.headers["content-type"] ?? "")) setTimeout(pass, HELD_MS);
    else pass();
  });
  passed.on("error", () => answer.destroy());
  answer.on("close", () => passed.destroy());
  asked.pipe(passed);
}).listen(Number(process.env["PORT"]));
