import { fileURLToPath } from "node:url";

/** Where Spul's source is, for every link the site has to it. */
export const REPOSITORY = "https://github.com/AutomatedTester/spul";

/** The branch those links show. */
export const BRANCH = "trunk";

/** The repository this site is in. */
export const ROOT = fileURLToPath(new URL("../../../", import.meta.url));
