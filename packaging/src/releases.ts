/** What a release is made of, and what has to be so before there is one. */
import { sectionOf } from "./changelog.ts";
import { type Manifest, main } from "./packages.ts";
import { packageOf, systems } from "./systems.ts";

/** Each package of a release, in the order they go to npm: `@spul/test` needs
 * the others, so it is last. */
export const names: readonly string[] = [...systems.map(packageOf), main];

/** A release as people get it, or a trial of the next one: 0.2.0-rc.1. */
const VERSION = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-rc\.[1-9]\d*)?$/;

export const isTrial = (version: string): boolean => version.includes("-");

/** npm's name for the newest version of a kind. `latest` is what it installs
 * when no version is named. */
export const tagOf = (version: string): string => (isTrial(version) ? "next" : "latest");

function checked(version: string): string {
  if (!VERSION.test(version)) throw new Error(`${JSON.stringify(version)} is not a version such as 0.2.0, or 0.2.0-rc.1 for a trial`);
  return version;
}

/** The root Cargo.toml with `version`, which every crate and package takes. */
export function inManifest(toml: string, version: string): string {
  checked(version);
  return toml.replace(/^(\[workspace\.package\][^[]*?^version = ")[^"]+/ms, (_, before: string) => before + version);
}

/** Cargo.lock with `version` for the crates of this repository: those it does
 * not say a source of. */
export function inLock(lock: string, version: string): string {
  checked(version);
  return lock.replace(/^(\[\[package\]\]\r?\nname = "[^"]+"\r?\nversion = ")[^"]+("\r?\n)(?!source = )/gm, (_, before: string, after: string) => before + version + after);
}

/** A package's file. */
export interface Packed {
  file: string;
  /** As npm gives it: `sha512-` and the file's hash. */
  integrity: string;
  manifest: Manifest;
}

/** The packages of a release in the order they go to npm. */
export function ordered(packed: Packed[], version: string): Packed[] {
  for (const { manifest } of packed) {
    if (!names.includes(manifest.name)) throw new Error(`${manifest.name} is not one of Spul's packages`);
    if (manifest.version !== version) throw new Error(`${manifest.name} is ${manifest.version}, not ${version}`);
  }
  return names.map((name) => {
    const [found, twice] = packed.filter((p) => p.manifest.name === name);
    if (!found) throw new Error(`${name} is missing`);
    if (twice) throw new Error(`${name} is there twice`);
    return found;
  });
}

/** The integrity of each version npm has of a package; undefined when it does
 * not know the package. */
export type Found = Record<string, string> | undefined;

export interface Release {
  version: string;
  /** The repository's address that the packages give. */
  address: string;
  /** Where the workflow runs, as GitHub names it: `owner/name`. */
  repository: string;
  ref: string;
  changelog: string;
  /** What npm has, by package. */
  found: Map<string, Found>;
}

/** All that is in the way of a release, in words for the person releasing. */
export function obstacles({ version, address, repository, ref, changelog, found }: Release): string[] {
  const said: string[] = [];
  if (ref !== "refs/heads/trunk") said.push(`A release is made from trunk, and this is ${ref}.`);
  if (address !== `https://github.com/${repository}`) {
    said.push(`The root Cargo.toml gives the address ${address}, and this runs in ${repository}. npm takes a package only from the repository it names, letter for letter.`);
  }
  if (!isTrial(version)) {
    const section = sectionOf(changelog, version);
    if (section === undefined) said.push(`CHANGELOG.md has no section "## ${version} (date)". node packaging/src/version.ts ${version} makes it.`);
    else if (!section) said.push(`CHANGELOG.md has nothing under "## ${version}".`);
  }
  const taken = names.filter((name) => found.get(name)?.[version] !== undefined);
  if (taken.length) said.push(`npm has ${taken.join(", ")} ${version} already, and a version can't be used twice. Release a new one.`);
  const unknown = names.filter((name) => !found.get(name));
  if (unknown.length) said.push(`npm does not know ${unknown.join(", ")} yet, and takes a new package only from a person: see "The first time" in packaging/README.md.`);
  return said;
}

/** What npm does not have yet of a release. A run whose failed jobs are run
 * again has the same files. A new run does not: it builds them afresh. */
export function left(packed: Packed[], found: Map<string, Found>): Packed[] {
  return packed.filter(({ manifest: { name, version }, integrity }) => {
    const there = found.get(name)?.[version];
    if (there !== undefined && there !== integrity) throw new Error(`npm has another ${name} ${version} already, and a version can't be used twice. To finish a release that stopped half-way, run the failed jobs of its run again. Otherwise release a new version.`);
    return there === undefined;
  });
}

/** What npm asks of a workflow before it takes a package from it. */
export const publisher = { file: "release.yml", environment: "npm" };

/** What a person has npm do once for each package: take the name, with a
 * package that only says what it is for, and then let the workflow stage
 * releases of it, but not publish them. */
export function claims(found: Map<string, Found>, address: string): { name: string; args: string[] }[] {
  const repository = address.replace("https://github.com/", "");
  const trust = ["--file", publisher.file, "--repository", repository, "--environment", publisher.environment, "--allow-stage-publish", "--yes"];
  return [
    ...names.filter((name) => !found.get(name)).map((name) => ({ name, args: ["publish", "--access", "public"] })),
    ...names.map((name) => ({ name, args: ["trust", "github", name, ...trust] })),
  ];
}
