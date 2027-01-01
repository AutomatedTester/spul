// Files that the page asks for and reads, such as one to upload. Reading one
// takes a while and no request, so nothing else says that it is under way.
//
// The browser closes the dialog for files at once when it is driven, and tells
// the page so with `cancel`. That can come late. A page that hears it after it
// was given its files may drop them again, so it is busy until it has.

import type { IdleTracker } from "./idle.ts";

const READERS = ["readAsArrayBuffer", "readAsBinaryString", "readAsDataURL", "readAsText"];
const BLOB_READERS = ["arrayBuffer", "bytes", "text"];

/** How long a page may not hear that the dialog it opened is closed. */
export const CLOSED_MS = 2000;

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

const takesFiles = (el: unknown): el is HTMLInputElement =>
  (el as Element | undefined)?.localName === "input" && (el as HTMLInputElement).type === "file";

/**
 * Keeps the page busy from when it opens the dialog for files until it hears
 * that it is closed. `setTimeout` must not be tracked work.
 */
export function trackDialogs(win: Window, tracker: IdleTracker, setTimeout: (then: () => void, ms: number) => unknown): void {
  const opens = (input: HTMLInputElement) => {
    if (win.navigator?.userActivation?.isActive === false) return undefined;
    const end = tracker.begin("pick file");
    for (const type of ["cancel", "change"]) input.addEventListener(type, end, { once: true });
    setTimeout(end, CLOSED_MS);
    return end;
  };
  win.addEventListener?.("click", (e) => {
    const input = e.composedPath()[0];
    if (!takesFiles(input)) return;
    const end = opens(input);
    // Once the page has heard of the click too.
    setTimeout(() => e.defaultPrevented && end?.(), 0);
  }, true);
  const { HTMLElement, HTMLInputElement } = win as unknown as Record<string, { prototype: object } | undefined>;
  // The window hears nothing of a click on an input that is in no document.
  if (HTMLElement) wrap(HTMLElement.prototype, "click", (native) => function (...args) {
    if (takesFiles(this) && !this.isConnected) opens(this);
    return Reflect.apply(native, this, args);
  });
  if (HTMLInputElement) wrap(HTMLInputElement.prototype, "showPicker", (native) => function (...args) {
    // It throws if it opens none.
    const result = Reflect.apply(native, this, args);
    if (takesFiles(this)) opens(this);
    return result;
  });
}
