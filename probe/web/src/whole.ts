// The bodies of answers, each in one part.
//
// A browser hands an answer to the page a few kilobytes at a time, as they
// come from another of its processes, and a page that reads a body as a stream
// finds more or fewer of them by chance, also of an answer that Spul gave the
// browser whole. What a page does with a part can differ from what it does
// with the whole: React shows what is still missing at a later time. So such a
// page is given all that has come, once there is no more.
//
// An answer from outside that is passed on can be a stream that goes on: what
// has come of one is given once nothing more has for SILENCE_MS. Gaps remain:
// the text of an XMLHttpRequest that is not over yet, a copy made with
// `Response.clone`, and what the browser itself takes in, as for `new Response`
// of a stream.

/** How long the parts of an answer that is whole are apart at most. */
export const SILENCE_MS = 250;

/** What reads a stream, or gives it to something that does. */
const READERS = ["getReader", "pipeThrough", "pipeTo", "tee", "cancel", "values", Symbol.asyncIterator];

type Method = (...args: unknown[]) => unknown;

/**
 * Has the page read `stream`, the body of an answer, in one part. The timers
 * are the browser's own, which are no work of the page's.
 */
export function giveWhole(
  stream: ReadableStream<Uint8Array<ArrayBuffer>>,
  setTimeout: (then: () => void, ms: number) => number,
  clearTimeout: (id: number | undefined) => void,
): void {
  const native = Object.getPrototypeOf(stream) as object;
  const isLocked = () => Reflect.get(native, "locked", stream) as boolean;
  const getReader = stream.getReader.bind(stream);
  /** What the page reads in place of the stream, from when it first does. */
  let whole: ReadableStream | undefined;
  for (const name of READERS) {
    const method = Reflect.get(native, name) as Method | undefined;
    if (!method) continue;
    const value = (...args: unknown[]) => {
      // It is being read in another way, and says so.
      if (!whole && isLocked()) return Reflect.apply(method, stream, args);
      whole ??= gathered(getReader, setTimeout, clearTimeout);
      return Reflect.apply(method, whole, args);
    };
    Object.defineProperty(stream, name, { value, configurable: true, writable: true });
  }
  Object.defineProperty(stream, "locked", {
    get: () => whole?.locked || (!whole && isLocked()),
    configurable: true,
  });
}

/** A stream of what the reader gives, with what comes close together in one part. */
function gathered(
  getReader: () => ReadableStreamDefaultReader<Uint8Array<ArrayBuffer>>,
  setTimeout: (then: () => void, ms: number) => number,
  clearTimeout: (id: number | undefined) => void,
): ReadableStream {
  // Taken once the page reads: until then it can still have the body whole.
  let reader: ReturnType<typeof getReader> | undefined;
  /** What the browser has been asked for, and not given in time. */
  let asked: ReturnType<ReturnType<typeof getReader>["read"]> | undefined;
  const silence = async (next: Promise<unknown>) => {
    let timer: number | undefined;
    const silent = new Promise<true>((then) => (timer = setTimeout(() => then(true), SILENCE_MS)));
    try {
      return (await Promise.race([next, silent])) === true;
    } finally {
      clearTimeout(timer);
    }
  };
  return new ReadableStream(
    {
      type: "bytes",
      async pull(controller) {
        reader ??= getReader();
        const parts: Uint8Array<ArrayBuffer>[] = [];
        for (;;) {
          asked ??= reader.read();
          if (parts.length > 0 && (await silence(asked))) break;
          const { done, value } = await asked;
          asked = undefined;
          if (!done) {
            parts.push(value);
            continue;
          }
          if (parts.length > 0) controller.enqueue(joined(parts));
          controller.close();
          // A reader into the page's own memory waits for this.
          if (parts.length === 0) controller.byobRequest?.respond(0);
          return;
        }
        controller.enqueue(joined(parts));
      },
      cancel: (why) => (reader ??= getReader()).cancel(why),
    },
    // Nothing is read that the page has not asked for.
    { highWaterMark: 0 },
  );
}

function joined(parts: Uint8Array<ArrayBuffer>[]): Uint8Array<ArrayBuffer> {
  if (parts.length === 1) return parts[0]!;
  const whole = new Uint8Array(parts.reduce((length, part) => length + part.length, 0));
  let at = 0;
  for (const part of parts) {
    whole.set(part, at);
    at += part.length;
  }
  return whole;
}
