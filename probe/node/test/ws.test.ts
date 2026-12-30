// The probe's own connection to the daemon.

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createServer, Socket, type AddressInfo } from "node:net";
import { test } from "node:test";
import { connect } from "../src/ws.ts";

test("a message does not wait until the last is acknowledged", async (t) => {
  // The system waits by default, up to 40 ms: long enough for a worker to say
  // that it ran a job before its sender's word that it was queued.
  const atOnce = t.mock.method(Socket.prototype, "setNoDelay");
  const server = createServer((conn) => {
    conn.once("data", (request) => {
      const key = /^sec-websocket-key: (.*)$/im.exec(request.toString())![1]!.trim();
      const accept = createHash("sha1").update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest("base64");
      conn.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
    });
    conn.on("error", () => {});
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => server.close());
  const { port } = server.address() as AddressInfo;
  const socket = await connect(`ws://127.0.0.1:${port}/`, 5_000, setTimeout, (timer) => clearTimeout(timer as NodeJS.Timeout));
  t.after(() => socket.close());
  assert.deepEqual(atOnce.mock.calls.map((call) => [(call.this as Socket).remotePort, call.arguments[0]]), [[port, true]]);
});
