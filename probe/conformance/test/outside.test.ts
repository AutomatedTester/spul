// What a service asks of other machines (spec/services.md, "Requests to
// the outside"): whichever client asks, it goes through Spul's proxy, and
// any other connection is refused and named to the daemon.

import { describe, test as nodeTest, type TestContext } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { FakeDaemon, type Connection } from "../src/daemon.ts";
import { LARGE, otherCertificate, Proxy } from "../src/outside.ts";
import { node, probes, type ProbeUnderTest } from "../src/probes.ts";
import { Service, unlessFailed } from "../src/service.ts";

const test = (name: string, fn: (t: TestContext) => Promise<void>) => nodeTest(name, { timeout: 20_000 }, fn);

interface Launched {
  conn: Connection;
  proxy: Proxy;
  service: Service;
}

async function launch(t: TestContext, probe: ProbeUnderTest, env: Record<string, string> = {}, clock: "virtual" | "real" = "virtual"): Promise<Launched> {
  const proxy = await Proxy.start();
  t.after(() => proxy.stop());
  const daemon = await FakeDaemon.start();
  t.after(() => daemon.stop());
  const starting = Service.start(t, probe, {
    ...proxy.variables(),
    OTHER_CA: otherCertificate,
    SPUL_PROBE_URL: daemon.url,
    SPUL_PROBE_TOKEN: "token-1",
    SPUL_SERVICE: "cart",
    ...env,
  });
  const conn = await unlessFailed(starting, daemon.connection());
  await unlessFailed(starting, conn.waitFor((m) => m.type === "hello", "hello"));
  conn.welcome({ clock });
  const service = await starting;
  t.after(() => assert.deepEqual(conn.invalid, [], "every message matches the schema"));
  return { conn, proxy, service };
}

const blocked = (conn: Connection) => conn.messages.filter((m) => m.type === "blocked").map((m) => `${m.host as string}:${m.port as number}`);

for (const probe of probes.filter((p) => p.outside)) {
  describe(`other machines and the ${probe.name} service probe`, { skip: probe.missing ?? false }, () => {
    test("each usual client asks the proxy, and is answered", async (t) => {
      const { conn, proxy, service } = await launch(t, probe);
      for (const url of ["https://api.mail.test/email", "http://api.mail.test:8025/email"]) {
        for (const via of ["", "&via=http", "&via=own"]) {
          const answer = await service.get(`/call?url=${encodeURIComponent(url)}${via}`);
          assert.deepEqual([answer.status, answer.body], [200, `GET ${url}`], `${url}${via}`);
        }
      }
      assert.deepEqual(blocked(conn), []);
      assert.deepEqual(proxy.failed, []);
    });

    test("any other connection to another machine is refused, each time", async (t) => {
      const { conn, proxy, service } = await launch(t, probe);
      for (let i = 0; i < 2; i++) {
        const answer = await service.get("/connect?host=smtp.mail.test&port=587");
        assert.equal(answer.status, 502);
        assert.match(answer.body, /Spul refused a connection to smtp\.mail\.test:587/);
      }
      await conn.waitFor(() => blocked(conn).length === 2, "both refusals");
      assert.deepEqual(blocked(conn), ["smtp.mail.test:587", "smtp.mail.test:587"]);
      assert.deepEqual(proxy.tunnels, []);
    });

    test("this machine is reached as ever", async (t) => {
      const { conn, proxy, service } = await launch(t, probe);
      const { hostname, port } = new URL(proxy.url);
      for (const host of [hostname, "localhost"]) {
        const answer = await service.get(`/connect?host=${host}&port=${port}`);
        assert.deepEqual([answer.status, answer.body], [200, "connected"], host);
      }
      assert.deepEqual(blocked(conn), []);
    });

    test("in an open world nothing is refused", async (t) => {
      const { conn, service } = await launch(t, probe, { SPUL_OUTSIDE: "open" });
      // A name that is no machine's, so it is asked of nobody.
      const answer = await service.get("/connect?host=smtp.mail.invalid&port=587");
      assert.equal(answer.status, 502);
      assert.doesNotMatch(answer.body, /Spul/);
      assert.deepEqual(blocked(conn), []);
    });
  });
}

describe("the clients that Node.js libraries bring", () => {
  // The flag is one that a worker thread cannot be given.
  const clients = { ...node, start: [process.execPath, "--max-old-space-size=512", fileURLToPath(new URL("../fixtures/node/clients.mjs", import.meta.url))] };
  const mail = "https://api.mail.test/email";
  const plain = "http://api.mail.test/email";
  // With Node.js's own support for the variables, and as before it had any.
  for (const support of ["1", "0"]) {
    test(`all ask the proxy, with NODE_USE_ENV_PROXY=${support}`, async (t) => {
      const { conn, proxy, service } = await launch(t, clients, { NODE_USE_ENV_PROXY: support });
      for (const [client, url] of [
        ["agent", mail],
        ["agent", mail],
        ["http-agent", plain],
        ["no-agent", mail],
        ["no-agent", plain],
        ["ca-list", mail],
        ["context", mail],
        ["dispatcher", mail],
        ["dispatcher", plain],
        ["fetch", mail],
        ["fetch", plain],
      ] as const) {
        const answer = await service.get(`/${client}?url=${encodeURIComponent(url)}`);
        assert.deepEqual([answer.status, answer.body], [200, `GET ${url}`], client);
      }
      assert.deepEqual(blocked(conn), []);
      assert.deepEqual(proxy.failed, []);
    });
  }

  test("an answer is whole though it is read after its connection closed", async (t) => {
    const { proxy, service } = await launch(t, clients, { NODE_USE_ENV_PROXY: "0" }, "real");
    for (const [client, url] of [
      ["late-agent", "https://api.mail.test/large"],
      ["late-dispatcher", "https://api.mail.test/large"],
      ["late-dispatcher", "http://api.mail.test/large"],
    ] as const) {
      const answer = await service.get(`/${client}?url=${encodeURIComponent(url)}`);
      assert.deepEqual([answer.status, answer.body], [200, String(LARGE)], `${client} ${url}`);
    }
    assert.deepEqual(proxy.failed, []);
  });

  // Windows drops what a client has yet to read of a connection that is reset.
  test("a proxy that resets a connection once it has answered fails no request", async (t) => {
    const { service } = await launch(t, clients, { NODE_USE_ENV_PROXY: "0" }, "real");
    const answer = await service.get(`/late-error?url=${encodeURIComponent("https://api.mail.test/reset")}`);
    assert.deepEqual([answer.status, answer.body], [200, "whole"]);
  });

  test("a client's own timeouts and events are as on a connection of its own", async (t) => {
    const { conn, service } = await launch(t, clients, { NODE_USE_ENV_PROXY: "0" });
    for (const [client, url, says] of [
      ["https-timeout", "https://api.mail.test/never", "gave up"],
      ["http-timeout", "http://api.mail.test/never", "gave up"],
      ["events", mail, "connect,secureConnect"],
    ] as const) {
      const answer = await service.get(`/${client}?url=${encodeURIComponent(url)}`);
      assert.deepEqual([answer.status, answer.body], [200, says], client);
    }
    const path = await service.get(`/path?url=${encodeURIComponent(mail)}`);
    assert.match(path.body, /^ENOENT /);
    assert.deepEqual(blocked(conn), []);
  });

  test("a client that connects again is refused again", async (t) => {
    const { conn, service } = await launch(t, clients, {}, "real");
    const answer = await service.get(`/again?url=${encodeURIComponent("http://queue.mail.test:6379")}`);
    assert.equal(answer.body, "ECONNREFUSED,ECONNREFUSED");
    await conn.waitFor(() => blocked(conn).length === 2, "both refusals");
    assert.deepEqual(blocked(conn), ["queue.mail.test:6379", "queue.mail.test:6379"]);
  });

  test("what is no HTTP is refused, in a worker thread too", async (t) => {
    const { conn, proxy, service } = await launch(t, clients);
    const refused: string[] = [];
    for (const [client, host] of [
      ["socket", "smtp.mail.test:587"],
      ["written", "smtp.mail.test:25"],
      ["awaited", "smtp.mail.test:26"],
      ["resolved", "smtp.mail.test:2525"],
      ["tls", "smtp.mail.test:465"],
      ["websocket", "live.mail.test:80"],
      ["worker", "queue.mail.test:5672"],
      ["worker-env", "queue.mail.test:5673"],
    ] as const) {
      const scheme = client === "websocket" ? "ws" : "http";
      const answer = await service.get(`/${client}?url=${encodeURIComponent(`${scheme}://${host}`)}`);
      assert.equal(answer.status, 502, client);
      assert.match(answer.body, /^ECONNREFUSED Spul refused a connection/, client);
      refused.push(host);
      await conn.waitFor(() => blocked(conn).length === refused.length, client);
    }
    assert.deepEqual(blocked(conn), refused);
    assert.deepEqual(proxy.tunnels, []);
  });

  // A machine's own proxy often listens on it, and would pass the request on.
  test("a proxy on this machine that is not Spul's is asked for no other machine", async (t) => {
    const local = await Proxy.start();
    t.after(() => local.stop());
    const { conn, service } = await launch(t, clients, { LOCAL_PROXY: local.url });
    const refused: string[] = [];
    for (const [client, url, host] of [
      ["local-tunnel", "https://api.mail.invalid/email", "api.mail.invalid:443"],
      ["local-dispatcher", "https://api.mail.invalid/email", "api.mail.invalid:443"],
      ["local-proxy", "http://api.mail.invalid/email", "api.mail.invalid:80"],
      ["local-proxy", "http://api.mail.invalid:8025/email", "api.mail.invalid:8025"],
      ["local-proxy", "https://api.mail.invalid/email", "api.mail.invalid:443"],
      ["local-ended", "http://api.mail.invalid/email", "api.mail.invalid:80"],
      ["local-callback", "http://api.mail.invalid/email", "api.mail.invalid:80"],
      ["local-kept", "http://api.mail.invalid/email", "api.mail.invalid:80"],
    ] as const) {
      const answer = await service.get(`/${client}?url=${encodeURIComponent(url)}`);
      assert.deepEqual([local.tunnels, local.asked.filter((asked) => !asked.endsWith("/kept"))], [[], []], client);
      assert.equal(answer.status, 502, client);
      assert.match(answer.body, /Spul refused a connection to api\.mail\.invalid/, client);
      refused.push(host);
      await conn.waitFor(() => blocked(conn).length >= refused.length, client);
      assert.deepEqual(blocked(conn), refused, client);
    }
  });

  test("a proxy on this machine is asked for this machine as ever", async (t) => {
    const local = await Proxy.start();
    t.after(() => local.stop());
    const { conn, service } = await launch(t, clients, { LOCAL_PROXY: local.url });
    const url = "http://localhost:4001/stock";
    const answer = await service.get(`/local-proxy?url=${encodeURIComponent(url)}`);
    assert.deepEqual([answer.status, answer.body], [200, `GET ${url}`]);
    // And a socket's `write` stays what the service made it.
    assert.equal((await service.get("/local-wrapped")).body, "3");
    assert.deepEqual(blocked(conn), []);
  });

  test("a client of HTTP/2 is heard at the proxy, which does not speak it", async (t) => {
    const { conn, proxy, service } = await launch(t, clients);
    const answer = await service.get(`/http2?url=${encodeURIComponent("https://grpc.mail.test")}`);
    assert.equal(answer.status, 502);
    assert.deepEqual(proxy.tunnels, ["grpc.mail.test:443"]);
    assert.deepEqual(blocked(conn), []);
  });
});
