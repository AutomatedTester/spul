// Runs in every page of a session that Cypress drives. In the page that runs
// the tests, it tells Spul of each Cypress command, and holds the next one
// until Spul has its picture of the page.
(tell) => {
  if (window.top !== window) return;

  // Commands that Cypress adds to those of a test.
  const OWN = new Set(["end-logGroup", "within-restore"]);

  let asked = 0;
  const waiting = new Map();
  Object.defineProperty(window, Symbol.for("spul.answer"), {
    value: (id) => {
      waiting.get(id)?.();
      waiting.delete(id);
    },
  });
  const say = (what) =>
    new Promise((answered) => {
      asked += 1;
      waiting.set(asked, answered);
      tell(JSON.stringify({ ...what, id: asked }));
    });

  // An argument as JSON can hold it: a page's own objects can be endless.
  const plain = (value) => {
    if (value === null || ["string", "number", "boolean"].includes(typeof value)) return value;
    if (Array.isArray(value)) return value.map(plain);
    if (value?.nodeType === Node.ELEMENT_NODE) return `<${value.localName}>`;
    // The tests are in a frame, whose Object is another than this page's.
    const kind = Object.getPrototypeOf(Object(value));
    if (kind === null || Object.getPrototypeOf(kind) !== null) return typeof value;
    return Object.fromEntries(
      Object.entries(value).map(([name, of]) => [
        name,
        of === null || typeof of !== "object" ? plain(of) : typeof of,
      ]),
    );
  };

  const follow = (cypress) => {
    if (typeof cypress?.on !== "function") return;
    let picture;
    let told = false;
    cypress.on("command:start:async", async (command) => {
      await picture;
      told = !OWN.has(command.get("name"));
      if (!told) return;
      await say({
        command: command.get("name"),
        args: plain([...(command.get("args") ?? [])]),
        test: cypress.currentTest?.titlePath?.join(" > "),
      });
    });
    cypress.on("command:end", () => {
      if (told) picture = say({ ok: true });
    });
    cypress.on("command:failed", (_command, error) => {
      picture = say({ ok: false, error: String(error?.message ?? error) });
    });
    cypress.on("test:after:run:async", () => picture);
  };

  // Cypress makes itself anew for each spec file.
  let current;
  Object.defineProperty(window, "Cypress", {
    configurable: true,
    enumerable: true,
    get: () => current,
    set: (cypress) => {
      current = cypress;
      follow(cypress);
    },
  });
}
