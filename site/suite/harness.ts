// Opens the website for the tests beside this file. The root spul.toml says
// that its built files answer at the address of the real one, and nothing
// else answers: so a page that asked another site for something would fail.
import { promoted, type Session } from "../../client/ts/src/index.ts";

/** A test in a session of its own, on the daemon that runs the suite. */
export const test = (name: string, body: (session: Session) => Promise<void>): void =>
  promoted(name, body, { test: `@spul/site-suite::${name}` });

/** Opens the page at `address`, such as `/docs/adopting/`. */
export const open = (session: Session, address: string) => session.open(`https://spul.dev${address}`);
