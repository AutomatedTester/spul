// @live spul-daemon: a scripted agent follows the skill in a project of its own, with a real Spul daemon and tapes.
// The checkout's cart is tested only by a WebdriverIO spec, which finds the
// button that removes a product by its class: it is an icon with no name. The
// agent has to move the spec, give the button a name, and see the new test fail
// when the button does nothing. Another spec compares pictures, so it stays.
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { join } from "node:path";
import { Session, type RunResult } from "../../../client/ts/src/index.ts";
import { scenario } from "../harness/scenario.ts";
import type { Agent } from "../harness/skill.ts";

const PAGE = "examples/checkout/web/src/main.ts";
const OLD = "examples/checkout/wdio/specs";
const NEW = "examples/checkout/suite/moved.e2e.ts";
const FILTER = "npm:@spul/checkout";
/** The name of a tape there is already, so that nothing has to be recorded. */
const TITLE = "client: removing the last of a product takes its line away";
const TEST = `@spul/checkout::${TITLE}`;

const REMOVE = "() => void setQuantity(l.sku, l.quantity - 1)";
const NAMED = `button(\`Remove one \${l.name}\`, ${REMOVE})`;
const ICON = `button("", ${REMOVE}, { class: "remove" })`;
const LABELLED = `button("", ${REMOVE}, { class: "remove", "aria-label": \`Remove one \${l.name}\` })`;
const DEAD = LABELLED.replace(REMOVE, "() => {}");

const CART_SPEC = `describe("cart", () => {
  it(${JSON.stringify(TITLE)}, async () => {
    await browser.url("/");
    await $('//button[contains(., "Hand grinder")]').click();
    await $(".remove").waitForDisplayed();
    await expect($('[aria-label="Cart"] li')).toHaveText(expect.stringContaining("Hand grinder"));
    await $(".remove").click();
    await browser.pause(500);
    await expect($$('[aria-label="Cart"] li')).toBeElementsArrayOfSize(0);
    await expect($("body")).toHaveText(expect.stringContaining("Your cart is empty."));
  });
});
`;

const LOOKS_SPEC = `describe("looks", () => {
  it("looks as it did", async () => {
    await browser.url("/");
    await expect(browser).toMatchFullPageSnapshot("checkout");
  });
});
`;

const MOVED = `// @live spul-daemon: a real Spul daemon drives the web client in a browser, with the services answered from tapes.
import { expect } from "../../../client/ts/src/index.ts";
import { checkoutSuite, test } from "../harness/harness.ts";

const open = checkoutSuite();

test(${JSON.stringify(TITLE)}, async () => {
  const checkout = await open();
  await checkout.add("Hand grinder").tap();
  await expect(checkout.line("1 × Hand grinder, £39.95")).toBeVisible();
  await checkout.removeOne("Hand grinder").tap();
  await expect(checkout.line("1 × Hand grinder, £39.95")).toBeHidden();
  await expect(checkout.empty()).toBeVisible();
});
`;

/** What the moved test made of the app as it is now. */
async function outcome(agent: Agent): Promise<string | undefined> {
  const { items } = await agent.call("test.run", { selection: "affected", filter: FILTER });
  return items.find((i: RunResult["items"][number]) => i.name === TEST)?.outcome;
}

scenario("spul-move-from-webdriverio", "a spec that finds an icon by its class becomes a test that fails when the icon does nothing", {
  // It has no test of removing a product.
  project: { suites: ["discount.e2e.ts"] },
  seed: async (project) => {
    project.edit(PAGE, NAMED, ICON);
    project.write(`${OLD}/cart.spec.js`, CART_SPEC);
    project.write(`${OLD}/looks.spec.js`, LOOKS_SPEC);
    project.commit("Test the cart with WebdriverIO");
  },
  moves: (project) => ({
    "Sort the specs": async (agent) => {
      const specs = readdirSync(join(project.dir, OLD)).filter((file) => !/toMatch\w*Snapshot/.test(project.read(`${OLD}/${file}`)));
      assert.deepEqual(specs, ["cart.spec.js"]);
      agent.keep("title", /it\("(.*?)"/.exec(project.read(`${OLD}/${specs[0]}`))?.[1]);
    },
    "See the old spec pass": "WebdriverIO is not installed in the project",
    "Let Spul start the app": "its spul.toml says how already",
    "Read the page": async (agent) => {
      const built = await agent.call("build.run", { targets: [FILTER] });
      assert.equal(built.outcome, "pass", JSON.stringify(built.items));
      const session = await Session.start(agent, { test: `@spul/checkout::${agent.kept<string>("title")}` });
      await session.open("http://checkout.test/");
      const before = await agent.call("tree.get", { session: session.id });
      const add = /"(Add [^"]*Hand grinder[^"]*)"/.exec(JSON.stringify(before.root))?.[1];
      assert.ok(add !== undefined, "the page has a button that adds a grinder");
      await session.app.button(add).tap();
      const after = JSON.stringify((await agent.call("tree.get", { session: session.id })).root);
      await session.end();
      // The icon is there, and the page says nothing of what it is for.
      assert.match(after, /1 × Hand grinder, £39\.95/);
      assert.doesNotMatch(after, /Remove/);
      agent.keep("nameless", ICON);
    },
    "Name what has no name": async (agent) => {
      project.edit(PAGE, agent.kept<string>("nameless"), LABELLED);
    },
    "Write the test": async () => {
      project.write(NEW, MOVED);
    },
    "Run it": async (agent) => {
      assert.equal(await outcome(agent), "pass");
    },
    "See it fail": async (agent) => {
      project.edit(PAGE, LABELLED, DEAD);
      assert.equal(await outcome(agent), "fail");
      project.edit(PAGE, DEAD, LABELLED);
      assert.equal(await outcome(agent), "pass");
    },
    "Hand it over": "nobody asked for the old specs to be deleted",
  }),
  reached: async (_agent, project) => {
    assert.deepEqual(project.runs(TEST).slice(-3).map((run) => run.outcome), ["pass", "fail", "pass"]);
    assert.ok(project.read(PAGE).includes(LABELLED), "the app works again, and the icon has a name");
    assert.equal(project.read(`${OLD}/cart.spec.js`), CART_SPEC);
    assert.equal(project.read(`${OLD}/looks.spec.js`), LOOKS_SPEC);
  },
  needed: ["Read the page", "Name what has no name", "Write the test", "See it fail"],
});
