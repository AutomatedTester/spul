// What a test prints, for the report of its failure. Node's test runner gives
// only what the whole file printed, whichever test it was.
import { AsyncLocalStorage } from "node:async_hooks";

/** Where the reporter that Spul gives a test runner looks for it
 * (crates/spul-build/src/npm.rs). */
const OUTPUT = "spulOutput";

/** As much of it as is kept: the end. */
const MOST = 64 * 1024;

interface Printed { text: string }
const printing = new AsyncLocalStorage<Printed>();
let listening = false;

/** Hears what is written from here on. It is written all the same. */
function listen(): void {
  if (listening) return;
  listening = true;
  for (const stream of [process.stdout, process.stderr]) {
    const write = stream.write;
    stream.write = function (this: typeof stream, ...args: Parameters<typeof write>): boolean {
      const printed = printing.getStore();
      // What console.log writes is text. The bytes are the test runner's own.
      const text: unknown = args[0];
      if (printed && typeof text === "string") printed.text = (printed.text + text).slice(-MOST);
      return write.apply(this, args);
    } as typeof write;
  }
}

/** Runs a test's body. The error it ends with, if any, carries what the body
 * printed, where only Spul's reporter looks. */
export async function withOutput(body: () => Promise<void>): Promise<void> {
  listen();
  const printed: Printed = { text: "" };
  try {
    await printing.run(printed, body);
  } catch (error) {
    if (error instanceof Error && Object.isExtensible(error)) {
      Object.defineProperty(error, OUTPUT, { value: printed.text, enumerable: false, configurable: true });
    }
    throw error;
  }
}
