// Files that the page reads, such as one it was just given to upload. Reading
// one takes a while and no request, so nothing else says that it is under way.

import type { IdleTracker } from "./idle.ts";

const READERS = ["readAsArrayBuffer", "readAsBinaryString", "readAsDataURL", "readAsText"];
const BLOB_READERS = ["arrayBuffer", "bytes", "text"];

type Method = (this: unknown, ...args: unknown[]) => unknown;

/** The parts of a window that read files. */
interface Reads {
  FileReader?: { prototype: object };
  Blob?: { prototype: object };
  createImageBitmap?: Method;
}

/** Puts a method that calls the native one in its place. */
function wrap(of: object, name: string, by: (native: Method) => Method): void {
  const native = (of as Record<string, unknown>)[name];
  if (typeof native !== "function") return;
  const value = by(native as Method);
  Object.defineProperty(of, name, { value, configurable: true, writable: true });
}

/** Keeps the page busy while a promise is pending. */
function until(tracker: IdleTracker, native: Method): Method {
  return function (...args) {
    const reading = Reflect.apply(native, this, args) as Promise<unknown>;
    const end = tracker.begin("read file");
    reading.then(end, end);
    return reading;
  };
}

/** Keeps the page busy while it reads a file. */
export function trackFiles(win: Window, tracker: IdleTracker): void {
  const { FileReader, Blob, createImageBitmap } = win as unknown as Reads;
  for (const name of READERS) {
    if (!FileReader) break;
    wrap(FileReader.prototype, name, (native) => function (...args) {
      // It throws if this reader is reading already.
      Reflect.apply(native, this, args);
      const end = tracker.begin("read file");
      (this as EventTarget).addEventListener("loadend", end, { once: true });
    });
  }
  for (const name of BLOB_READERS) if (Blob) wrap(Blob.prototype, name, (native) => until(tracker, native));
  if (createImageBitmap) wrap(win, "createImageBitmap", (native) => until(tracker, native));
}
