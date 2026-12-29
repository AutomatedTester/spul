/**
 * How much of CI a change needs on Windows, where the jobs take nearly half of
 * all the machine time. Code for Windows needs all that the change can affect,
 * shared code a small check, and code for Unix alone nothing. A push to trunk
 * runs all of it whatever changed.
 *
 * Code for one platform is in a file named for it, such as system_windows.rs,
 * or is found by what it says, such as `cfg(windows)`.
 */
import type { Reach } from "./plan.ts";

export type Need = "none" | "small" | "all";

/** How shared Rust picks the file for a platform: that is in the files. */
const PICKS_A_FILE = /cfg_attr\((windows|unix|not\((windows|unix)\)|target_os = "\w+"), path = "[^"]+"\)/g;

const IN_CODE: [RegExp, RegExp][] = [
  [/\.(rs|toml)$/, /\bcfg(_attr)?!?\s*\([^;{\]]*\b(windows|unix|target_os|target_family)\b|\bstd::os::(windows|unix)\b|\bconsts::OS\b/],
  [/\.([cm]?[jt]s|tsx|vue)$/, /\bwin32\b|\bos\.platform\(|"junction"/],
  [/\.(py|toml)$/, /\bos\.name\b|\bsys\.platform\b|\bplatform_system\b|\bplatform\.system\b/],
  [/\.(rb|ru)$|(^|\/)Gemfile$/, /\bwin_platform\b|\bmswin|\bmingw|\bRUBY_PLATFORM\b|\bhost_os\b|:windows\b|respond_to\?\(:fork\)/],
];

/** The tests in a Rust file: rustfmt has only their end at the start of a line. */
const RUST_TESTS = /^#\[cfg\((?:test|all\(test, unix\))\)\]\nmod \w+ \{$[^]*?^\}$/gm;

/** `text` without the marks of tests that Windows never builds. */
const forWindows = (text: string) =>
  text.replaceAll(/not\(windows\)|\bstd::os::unix\b/g, "").replaceAll(/\b(unix|target_os = "(linux|macos)")/g, "");

/** What in `text` can say that it is for one platform. */
function telling(file: string, text: string): string {
  const code = text.replaceAll(PICKS_A_FILE, "");
  if (/^crates\/[^/]+\/tests\/.*\.rs$/.test(file)) return forWindows(code);
  return file.endsWith(".rs") ? code.replaceAll("\r\n", "\n").replaceAll(RUST_TESTS, forWindows).replaceAll("#[cfg(all(test, unix))]", "") : code;
}

/**
 * What sets up the jobs, how services start, what is installed, which can
 * differ by platform, and what is claimed of Windows.
 */
const FOR_ALL = [
  /^\.github\//,
  /(^|\/)(package(-lock)?\.json|pnpm-lock\.yaml|yarn\.lock|pyproject\.toml|uv\.lock|requirements[^/]*\.txt|Gemfile(\.lock)?|\.ruby-version|Cargo\.lock)$/,
  /^(spul\.toml|docs\/frameworks\.md|Cargo\.toml|rust-toolchain\.toml|\.gitattributes)$/,
  /[._-]windows\.\w+$/,
];

/** The kinds of file whose code can be told to be for no one platform. */
const TELLS = /(^|\/)\.(gitignore|editorconfig|env\.example)$|\.(rs|toml|[cm]?[jt]sx?|vue|svelte|py|rb|ru|erb|html|css|scss|sql|json|jsonl|md|svg|txt|ya?ml)$/;

/** What `file` needs, from what it can affect and its text before and after the change. */
export function needed(file: string, reach: Reach, texts: string[]): Need {
  if (reach !== "everything" && !reach.length) return "none";
  if (/_(unix|linux|macos)\.rs$/.test(file)) return "none";
  if (FOR_ALL.some((rule) => rule.test(file))) return "all";
  if (file.startsWith("docs/")) return "none";
  if (!TELLS.test(file)) return "all";
  const found = IN_CODE.some(([name, code]) => name.test(file) && texts.some((text) => code.test(telling(file, text))));
  return found ? "all" : "small";
}
