// @live spul-daemon: a scripted agent follows the skill in a project of its own, with a real browser that Spul records.
// The project has a browser test that is not written for Spul: a small
// WebDriver client. It fails, and says only that the page has no total. The
// agent has to send it to Spul, record it and find the request that failed.
import assert from "node:assert/strict";
import { scenario } from "../harness/scenario.ts";

const SUITE = "browser-tests/total.mjs";
const DRIVER = '"http://127.0.0.1:4444"';

const TEST = `import { createServer } from "node:http";
const page = "<script>fetch('/api/total').then((r) => { document.title = r.ok ? 'total' : 'no total'; })</script>";
const app = createServer((request, response) => {
  if (request.url === "/api/total") response.writeHead(500).end();
  else response.setHeader("content-type", "text/html").end(page);
}).listen(0, "127.0.0.1");
await new Promise((listening) => app.once("listening", listening));

const send = async (method, path, body) => {
  const answer = await fetch(new URL(path, ${DRIVER}), { method, body: body && JSON.stringify(body) });
  return (await answer.json()).value;
};
const { sessionId } = await send("POST", "/session", { capabilities: {} });
await send("POST", \`/session/\${sessionId}/url\`, { url: \`http://127.0.0.1:\${app.address().port}/\` });
const script = "const done = arguments[0]; const look = () => (document.title ? done(document.title) : requestAnimationFrame(look)); look();";
const title = await send("POST", \`/session/\${sessionId}/execute/async\`, { script, args: [] });
await send("DELETE", \`/session/\${sessionId}\`);
console.log(title);
process.exit(title === "total" ? 0 : 1);
`;

scenario("spul-record-suite", "a test that says only that it failed is recorded, and the request behind it found", {
  project: { suites: [] },
  seed: async (project) => {
    project.write(SUITE, TEST);
    project.commit("Test the total in a browser");
  },
  moves: (project) => ({
    "Find where it opens the browser": async (agent) => {
      assert.ok(project.read(SUITE).includes(DRIVER));
      agent.keep("driver", DRIVER);
    },
    "Send it to Spul": async (agent) => {
      const driver = agent.kept<string>("driver");
      project.edit(SUITE, driver, `process.env.SPUL_WEBDRIVER_URL ?? ${driver}`);
    },
    "Record one spec file": async (agent) => {
      const { code, stdout, stderr } = await agent.command("record", "--", "node", SUITE);
      assert.equal(code, 1, `${stdout}${stderr}`);
      const run = /^recorded (\S+)$/m.exec(stdout)?.[1];
      assert.ok(run !== undefined, `a run is recorded: ${stdout}${stderr}`);
      agent.keep("run", run);
    },
    "Read the recording": async (agent) => {
      const { events } = await agent.call("timeline.query", { run: agent.kept<string>("run"), streams: ["action", "network", "log"] });
      const answers = events.map((event) => event.body as { phase?: string; url?: string; status?: number });
      agent.keep("failed", answers.filter((a) => a.phase === "response" && (a.status ?? 0) >= 500).map((a) => new URL(a.url!).pathname));
    },
    "Hand it over": "there is nobody to hand it to",
  }),
  reached: async (agent) => {
    assert.deepEqual(agent.kept("failed"), ["/api/total"]);
  },
  needed: ["Find where it opens the browser", "Send it to Spul", "Record one spec file", "Read the recording"],
});
