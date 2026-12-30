// Runs in every page of a session that Cypress drives. In the page that runs
// the tests, it tells Spul of each Cypress command, and holds the next one
// until Spul has its picture of the page. Whatever goes wrong here is kept
// from Cypress: the tests have to end as they would without Spul.
(tell) => {
  if (window.top !== window) return;

  // Commands that Cypress adds to those of a test.
  const OWN = new Set(["end-logGroup", "within-restore"]);
  // How much is told of an argument: of a text, of a list, and how deep.
  const LONGEST = 1000;
  const MOST = 20;
  const DEEPEST = 3;
  // How long a picture may take at most, in milliseconds.
  const PATIENCE = 1500;

  let asked = 0;
  const waiting = new Map();
  Object.defineProperty(window, Symbol.for("spul.answer"), {
    value: (id) => {
      waiting.get(id)?.();
      waiting.delete(id);
    },
  });
  const say = (what, patience) =>
    new Promise((answered) => {
      asked += 1;
      waiting.set(asked, answered);
      // Spul gives up first, so what it records is never of a later moment.
      setTimeout(answered, patience * 1.5);
      tell(JSON.stringify({ ...what, asked, patience }));
    });

  const text = (value) => {
    const cut = value.length > LONGEST ? `${value.slice(0, LONGEST)}…` : value;
    return cut.toWellFormed();
  };
  // An argument as JSON can hold it: a page's own objects can be endless.
  const plain = (value, deep = 0) => {
    try {
      if (typeof value === "string") return text(value);
      if (value === null || ["number", "boolean"].includes(typeof value)) return value;
      if (typeof value !== "object" || deep === DEEPEST) return typeof value;
      if (Array.isArray(value)) return value.slice(0, MOST).map((of) => plain(of, deep + 1));
      if (value.nodeType === Node.ELEMENT_NODE) return `<${value.localName}>`;
      if (Object.prototype.toString.call(value) === "[object RegExp]") return text(String(value));
      // The tests are in a frame, whose Object is another than this page's.
      const kind = Object.getPrototypeOf(value);
      if (kind === null || Object.getPrototypeOf(kind) !== null) return "object";
      const names = Object.keys(value).slice(0, MOST);
      return Object.fromEntries(names.map((name) => [text(name), of(value, name, deep + 1)]));
    } catch {
      return typeof value;
    }
  };
  const of = (value, name, deep) => {
    try {
      return plain(value[name], deep);
    } catch {
      return "unreadable";
    }
  };

  const follow = (cypress) => {
    if (typeof cypress?.on !== "function") return;
    let last = 0;
    // The command that runs, if it is one of the test's.
    let running;
    let picture;
    const patience = () => {
      // Waiting counts as the command's own time.
      const command = Number(cypress.config?.("defaultCommandTimeout"));
      return command > 0 ? Math.min(PATIENCE, command / 4) : PATIENCE;
    };
    const on = (event, handler) =>
      cypress.on(event, async (...args) => {
        try {
          await handler(...args);
        } catch (error) {
          console.debug("Spul could not record a Cypress command:", error);
        }
      });
    on("command:start:async", async (command) => {
      await picture;
      running = undefined;
      const name = command.get("name");
      if (OWN.has(name)) return;
      last += 1;
      running = last;
      const args = plain([...(command.get("args") ?? [])]);
      const test = plain(cypress.currentTest?.titlePath?.join(" > "));
      await say({ id: running, command: name, args, test }, patience());
    });
    const ended = (how) => {
      picture = say({ reply_to: running, ...how }, patience());
      running = undefined;
    };
    on("command:end", () => {
      if (running) ended({ ok: true });
    });
    // Also for what fails between two commands, such as the app itself.
    on("command:failed", (_command, error) =>
      ended({ ok: false, error: text(String(error?.message ?? error)) }),
    );
    on("test:after:run:async", () => picture);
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
