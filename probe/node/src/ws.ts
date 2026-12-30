// Just enough of a WebSocket client for the probe's one connection to the
// daemon: text frames, ping and close, over `ws://` or `wss://`. The probe
// builds it on `net` and `tls` rather than `http` (which it instruments)
// or a package (the service may not have one), and it runs on Node.js 20.6,
// which has no global WebSocket.

import nodeCrypto, { createHash } from "node:crypto";
import net from "node:net";
import tls from "node:tls";

/** The runtime's own, kept from before a virtual clock seeds `node:crypto`. */
const randomBytes = nodeCrypto.randomBytes;

/** One open connection. */
export interface Socket {
  send(text: string): void;
  close(): void;
  /** Lets the process exit while the connection is open, or not. */
  ref(on: boolean): void;
  /**
   * Takes each text message. Messages that arrive while there is no
   * handler (`null`, as at first) wait, in order, for the next one.
   */
  handle(handler: ((text: string) => void) | null): void;
  /** Called once, when the connection closes; at once if it already has. */
  onClose(handler: (reason: string) => void): void;
  readonly closed: boolean;
}

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/**
 * Opens a WebSocket to `url`. Rejects when the connection or the handshake
 * fails, or after `timeoutMs`, which runs on `setTimer`: the probe passes
 * the runtime's own timer, before its clock replaced it.
 */
export function connect(
  url: string,
  timeoutMs: number,
  setTimer: (cb: () => void, ms: number) => { unref?(): unknown },
  clearTimer: (t: unknown) => void,
): Promise<Socket> {
  const target = new URL(url);
  if (target.protocol !== "ws:" && target.protocol !== "wss:") {
    return Promise.reject(new Error(`not a WebSocket URL: ${url}`));
  }
  const secure = target.protocol === "wss:";
  const port = Number(target.port || (secure ? 443 : 80));
  const host = target.hostname.replace(/^\[|\]$/g, "");
  const key = randomBytes(16).toString("base64");
  return new Promise((resolve, reject) => {
    const raw: net.Socket = secure
      ? tls.connect({ host, port, servername: net.isIP(host) ? undefined : host })
      : net.connect({ host, port });
    // Without it, a message waits up to 40 ms for the last to be acknowledged.
    raw.setNoDelay(true);
    let settled = false;
    const fail = (e: Error) => {
      if (settled) return;
      settled = true;
      clearTimer(timer);
      raw.destroy();
      reject(e);
    };
    const timer = setTimer(() => fail(new Error(`no answer from ${url} in ${timeoutMs} ms`)), timeoutMs);
    raw.on("error", fail);
    raw.once("close", () => fail(new Error(`${url} closed the connection before the handshake`)));
    raw.once(secure ? "secureConnect" : "connect", () => {
      raw.write(
        `GET ${target.pathname}${target.search} HTTP/1.1\r\n` +
          `Host: ${target.host}\r\n` +
          "Upgrade: websocket\r\nConnection: Upgrade\r\n" +
          `Sec-WebSocket-Key: ${key}\r\nSec-WebSocket-Version: 13\r\n\r\n`,
      );
    });
    let head = Buffer.alloc(0);
    const onHead = (chunk: Buffer) => {
      head = Buffer.concat([head, chunk]);
      const end = head.indexOf("\r\n\r\n");
      if (end < 0) return;
      raw.off("data", onHead);
      const lines = head.subarray(0, end).toString("latin1").split("\r\n");
      if (!/^HTTP\/1\.1 101\b/.test(lines[0] ?? "")) {
        fail(new Error(`the daemon refused the probe: ${lines[0] ?? "no status"}`));
        return;
      }
      const expected = createHash("sha1").update(key + GUID).digest("base64");
      const accept = lines.find((l) => /^sec-websocket-accept:/i.test(l))?.slice(21).trim();
      if (accept !== expected) {
        fail(new Error("the daemon's handshake has the wrong Sec-WebSocket-Accept"));
        return;
      }
      settled = true;
      clearTimer(timer);
      raw.off("error", fail);
      resolve(open(raw, head.subarray(end + 4)));
    };
    raw.on("data", onHead);
  });
}

function open(raw: net.Socket, rest: Buffer): Socket {
  let buffer = rest;
  let fragments: Buffer[] = [];
  /** The opcode of the message being reassembled, from its first frame. */
  let fragmented = 0;
  let closed = false;
  let closeReason = "";
  let handler: ((text: string) => void) | null = null;
  const waiting: string[] = [];
  const closeHandlers: Array<(reason: string) => void> = [];
  const deliver = (text: string) => {
    if (handler) handler(text);
    else waiting.push(text);
  };
  const socket: Socket = {
    send(text) {
      if (!closed) raw.write(frame(0x1, Buffer.from(text, "utf8")));
    },
    close() {
      if (closed) return;
      raw.end(frame(0x8, Buffer.alloc(0)));
      finish("closed by the probe", false);
    },
    ref(on) {
      if (on) raw.ref();
      else raw.unref();
    },
    handle(next) {
      handler = next;
      while (handler && waiting.length) handler(waiting.shift()!);
    },
    onClose(next) {
      if (closed) next(closeReason);
      else closeHandlers.push(next);
    },
    get closed() {
      return closed;
    },
  };
  /** `destroy` false lets a close frame just written reach the daemon. */
  const finish = (reason: string, destroy = true) => {
    if (closed) return;
    closed = true;
    closeReason = reason;
    if (destroy) raw.destroy();
    for (const h of closeHandlers.splice(0)) h(reason);
  };
  const read = () => {
    for (;;) {
      if (buffer.length < 2) return;
      const b0 = buffer[0]!;
      const b1 = buffer[1]!;
      let length = b1 & 0x7f;
      let offset = 2;
      if (length === 126) {
        if (buffer.length < 4) return;
        length = buffer.readUInt16BE(2);
        offset = 4;
      } else if (length === 127) {
        if (buffer.length < 10) return;
        length = Number(buffer.readBigUInt64BE(2));
        offset = 10;
      }
      const masked = (b1 & 0x80) !== 0;
      const maskAt = offset;
      if (masked) offset += 4;
      if (buffer.length < offset + length) return;
      let payload = buffer.subarray(offset, offset + length);
      if (masked) {
        const mask = buffer.subarray(maskAt, maskAt + 4);
        payload = Buffer.from(payload.map((b, i) => b ^ mask[i % 4]!));
      }
      buffer = buffer.subarray(offset + length);
      const fin = (b0 & 0x80) !== 0;
      const opcode = b0 & 0x0f;
      if (opcode === 0x8) {
        const reason = payload.length > 2 ? payload.subarray(2).toString("utf8") : "closed by the daemon";
        if (!closed) raw.end(frame(0x8, payload.subarray(0, 2)));
        finish(reason, false);
        return;
      }
      if (opcode === 0x9) {
        raw.write(frame(0xa, payload));
        continue;
      }
      if (opcode === 0xa) continue;
      if (opcode !== 0x0) {
        fragmented = opcode;
        fragments = [];
      }
      // Text only: the daemon sends no binary messages.
      if (fragmented === 0x1) fragments.push(payload);
      if (fin) {
        if (fragmented === 0x1) deliver(Buffer.concat(fragments).toString("utf8"));
        fragments = [];
        fragmented = 0;
      }
    }
  };
  raw.on("data", (chunk: Buffer) => {
    buffer = buffer.length ? Buffer.concat([buffer, chunk]) : chunk;
    read();
  });
  raw.on("error", (e) => finish(e.message));
  raw.on("close", () => finish("the connection closed"));
  read();
  return socket;
}

/** A client frame: always masked, always final. */
function frame(opcode: number, payload: Buffer): Buffer {
  const length = payload.length;
  const head = length < 126 ? 2 : length < 65536 ? 4 : 10;
  const out = Buffer.alloc(head + 4 + length);
  out[0] = 0x80 | opcode;
  if (length < 126) out[1] = 0x80 | length;
  else if (length < 65536) {
    out[1] = 0x80 | 126;
    out.writeUInt16BE(length, 2);
  } else {
    out[1] = 0x80 | 127;
    out.writeBigUInt64BE(BigInt(length), 2);
  }
  const mask = randomBytes(4);
  mask.copy(out, head);
  for (let i = 0; i < length; i++) out[head + 4 + i] = payload[i]! ^ mask[i % 4]!;
  return out;
}
