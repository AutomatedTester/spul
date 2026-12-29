// The cart service as it starts: the jobs an earlier run left are found
// before it takes a request, whose own job would else be found with them
// and queued a second time.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { connect, createServer, type AddressInfo, type Server } from "node:net";
import { test } from "node:test";
import { freePort } from "../scripts/postgres.ts";
import { CART } from "../scripts/services.ts";

async function listen(server: Server): Promise<number> {
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  return (server.address() as AddressInfo).port;
}

/** Whether anything accepts connections on `port`. */
function accepts(port: number): Promise<boolean> {
  return new Promise((resolve) => {
    const socket = connect(port, "127.0.0.1");
    socket.once("connect", () => {
      socket.destroy();
      resolve(true);
    });
    socket.once("error", () => resolve(false));
  });
}

test("the cart takes no request before it has found the jobs an earlier run left", { timeout: 60_000 }, async () => {
  // The port the cart is told to listen on. The database below is given
  // none from its range.
  const port = await freePort();
  // A database that never answers: the cart's first connection to it, with
  // no request sent, is the one that looks for those jobs.
  let asked: () => void = () => undefined;
  const looking = new Promise<void>((resolve) => (asked = resolve));
  const database = createServer((socket) => {
    socket.on("error", () => undefined);
    asked();
  });
  const url = `postgres://cart@127.0.0.1:${await listen(database)}/cart`;
  const env = { ...process.env, PORT: String(port), DATABASE_URL: url, SPUL_SERVICE_PRICING_URL: "http://127.0.0.1:1" };
  const cart = spawn(process.execPath, ["src/server.ts"], { cwd: CART, env, stdio: ["ignore", "ignore", "inherit"] });
  const exited = new Promise((resolve) => cart.once("exit", resolve));
  try {
    await looking;
    assert.equal(await accepts(port), false, "the cart already listens");
  } finally {
    // Outright: asked to stop, it can wait for the database.
    cart.kill("SIGKILL");
    await exited;
    database.close();
  }
});
