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
// has come of one is given once nothing more has for SILENCE_MS, or after
// WAIT_MS. Gaps remain:
// the text of an XMLHttpRequest that is not over yet, a copy made with
// `Response.clone`, and what the browser itself takes in, as for `new Response`
// of a stream.

/** How long the parts of an answer that is whole are apart at most. */
export const SILENCE_MS = 250;

/** How long a page waits for more once a part has come. */
export const WAIT_MS = 1000;

/** The browser's own: a page can put another in its place. */
const Stream = globalThis.ReadableStream;

/** What reads a stream, or gives it to something that does. */
const READERS = ["getReader", "pipeThrough", "pipeTo", "tee", "cancel", "values", Symbol.asyncIterator];

type Method = (...args: unknown[]) => unknown;

/**
 * Has the page read `stream`, the body of an answer, in one part. The timers
 * are the browser's own, which are no work of the page's. `heard` is called as
 * each part comes from the browser, which can be long before the page has it.
 */
export function giveWhole(
  stream: ReadableStream<Uint8Array<ArrayBuffer>>,
  setTimeout: (then: () => void, ms: number) => number,
  clearTimeout: (id: number | undefined) => void,
  heard: () => void,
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
      whole ??= gathered(getReader, setTimeout, clearTimeout, heard);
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
  heard: () => void,
): ReadableStream {
  // Taken once the page reads: until then it can still have the body whole.
  let reader: ReturnType<typeof getReader> | undefined;
  /** What the browser has been asked for, and not given in time. */
  let asked: ReturnType<ReturnType<typeof getReader>["read"]> | undefined;
  const after = (ms: number) => {
    let timer: number | undefined;
    const isOver = new Promise<true>((then) => (timer = setTimeout(() => then(true), ms)));
    return { isOver, end: () => clearTimeout(timer) };
  };
  /** Whether what comes next is for the next part: it takes a while, or is an error. */
  const isLater = async (next: Promise<unknown>, waited: Promise<true>) => {
    const silence = after(SILENCE_MS);
    const failed = next.then(
      () => false,
      () => true,
    );
    const said = await Promise.race([failed, silence.isOver, waited]);
    silence.end();
    return said;
  };
  return new Stream(
    {
      type: "bytes",
      async pull(controller) {
        reader ??= getReader();
        const parts: Uint8Array<ArrayBuffer>[] = [];
        let wait: ReturnType<typeof after> | undefined;
        let isDone = false;
        for (;;) {
          asked ??= reader.read();
          if (wait && (await isLater(asked, wait.isOver))) break;
          const { done, value } = await asked;
          isDone = done;
          if (done) break;
          asked = undefined;
          parts.push(value);
          heard();
          wait ??= after(WAIT_MS);
        }
        wait?.end();
        if (parts.length > 0) controller.enqueue(joined(parts));
        if (!isDone) return;
        controller.close();
        // Readers into the page's own memory wait for this.
        controller.byobRequest?.respond(0);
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
