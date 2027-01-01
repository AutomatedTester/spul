// Writes generated/<name>.js for each probe: src/<name>.ts and what it
// imports (the tree probe uses the Selenium atoms) bundled by esbuild into
// one plain script that defines `var __spul<Name>` with the module's
// exports. The daemon embeds the files and runs them inside its BiDi
// preload functions.
// Run with `npm run bundle -w probe/web`.

import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { build, type Plugin } from "esbuild";

/** The probes the daemon injects, by source file name. */
export const PROBES = ["tree", "idle", "clock"] as const;
export type Probe = (typeof PROBES)[number];

/** The global each probe's bundle defines, such as `__spulTree`. */
export const globalName = (name: Probe) => `__spul${name[0]!.toUpperCase()}${name.slice(1)}`;

const ATOMS_NOTICE = `//
// Includes @selenium/atoms, licensed under the Apache License, Version 2.0
// (https://www.apache.org/licenses/LICENSE-2.0; a copy is in
// probe/web/LICENSE.selenium-atoms). Its NOTICE:
//   Copyright 2011-2026 Software Freedom Conservancy
//   Copyright 2004-2011 Selenium committers
`;

/** A bug of the atoms that is put right as they are bundled, until a release of
 * theirs has the fix. `file` is how the file's path ends. */
export interface AtomsFix {
  file: string;
  bug: string;
  edits: { from: string; to: string }[];
}

export const ATOMS_FIXES: AtomsFix[] = [
  {
    // A child's text was trimmed before it was joined to its parent's, so
    // `Change<span> plan</span>` was named "Changeplan". These are the edits of
    // https://github.com/SeleniumHQ/selenium/pull/18537: take them out once the
    // release of @selenium/atoms in package.json has it.
    file: "core/accessibility/accname.js",
    bug: "https://github.com/SeleniumHQ/selenium/issues/18534",
    edits: [
      // Only the finished name is trimmed.
      {
        from: `
        const content = normalize(fromContent(element, t));
        if (content !== '') {
            return { text: content, source: 'content' };
        }
`,
        to: `
        const raw = fromContent(element, t);
        const content = normalize(raw);
        if (content !== '') {
            return { text: t.recursive ? raw : content, source: 'content' };
        }
        if (t.recursive) {
            unjoined = raw;
        }
`,
      },
      {
        from: "    // 2F, 2H\n",
        to: "    // 2F, 2H\n    let unjoined = '';\n",
      },
      // A child of only white space still parts the words around it.
      {
        from: "    return { text: '', source: 'none' };\n}\nfunction traversal(",
        to: "    return { text: unjoined, source: 'none' };\n}\nfunction traversal(",
      },
      // A line break that is not shown parts nothing.
      {
        from: `
        if (childElement.localName === 'br') {
            text += ' ';
            continue;
        }
        const childState = t.includeHidden ? 'rendered' : hiddenState(childElement, t.context);
        if (childState === 'subtree' || childState === 'contents') {
            continue;
        }
`,
        to: `
        const childState = t.includeHidden ? 'rendered' : hiddenState(childElement, t.context);
        if (childState === 'subtree' || childState === 'contents') {
            continue;
        }
        if (childElement.localName === 'br') {
            text += ' ';
            continue;
        }
`,
      },
    ],
  },
];

const noLongerFits = ({ file, bug }: AtomsFix) =>
  new Error(`the fix for ${file} no longer fits: see whether @selenium/atoms has its own by now (${bug})`);

/** `source` with the fix, each edit of which has to fit in exactly one place. */
export function fixed(source: string, fix: AtomsFix): string {
  for (const { from, to } of fix.edits) {
    if (source.split(from).length !== 2) throw noLongerFits(fix);
    source = source.replace(from, () => to);
  }
  return source;
}

/** Puts the atoms right. A bundle that has them needs every fix, so one whose
 * file is not there any more stops it too. */
const fixAtoms = (fixes: AtomsFix[]): Plugin => ({
  name: "fix-atoms",
  setup({ onLoad, onEnd }) {
    let hasAtoms = false;
    const left = new Set(fixes);
    onLoad({ filter: /[\\/]@selenium[\\/]atoms[\\/].*\.js$/ }, ({ path }) => {
      hasAtoms = true;
      const fix = fixes.find(({ file }) => path.replaceAll("\\", "/").endsWith(file));
      if (!fix) return;
      left.delete(fix);
      return { contents: fixed(readFileSync(path, "utf8"), fix), loader: "js" };
    });
    onEnd(({ errors }) => {
      const [fix] = left;
      if (hasAtoms && fix && errors.length === 0) throw noLongerFits(fix);
    });
  },
});

const header = (name: Probe) =>
  `// Generated from probe/web/src/${name}.ts by \`npm run bundle -w probe/web\`. Do not edit.\n` +
  (name === "tree" ? ATOMS_NOTICE : "");

export async function bundle(name: Probe = "tree", fixes = ATOMS_FIXES): Promise<string> {
  const result = await build({
    // Paths in the output are relative to probe/web, wherever this runs from.
    absWorkingDir: fileURLToPath(new URL("..", import.meta.url)),
    entryPoints: [`src/${name}.ts`],
    bundle: true,
    write: false,
    format: "iife",
    globalName: globalName(name),
    platform: "browser",
    target: "es2022",
    charset: "utf8",
    legalComments: "inline",
    logLevel: "silent",
    plugins: [fixAtoms(fixes)],
  });
  return header(name) + result.outputFiles[0]!.text;
}

if (import.meta.main) {
  mkdirSync(new URL("../generated/", import.meta.url), { recursive: true });
  for (const name of PROBES) {
    writeFileSync(new URL(`../generated/${name}.js`, import.meta.url), await bundle(name));
  }
}
