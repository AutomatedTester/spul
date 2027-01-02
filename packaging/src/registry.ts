/**
 * An npm registry on this machine that has the packages in a directory, and
 * sends the client to npm's own for all others. So a project installs Spul as
 * people will, by name, while nothing is published.
 */
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import type { Manifest } from "./packages.ts";
import type { Found } from "./releases.ts";

const NPM = "https://registry.npmjs.org";

/** The package.json in a package file. */
export function manifestIn(dir: string, file: string): Manifest {
  // By name in its directory: GNU tar takes the C: of a path for a host.
  const { stdout, stderr, status } = spawnSync("tar", ["-xzOf", file, "package/package.json"], { cwd: dir, encoding: "utf8" });
  if (status !== 0) throw new Error(`cannot read ${file}: ${stderr}`);
  return JSON.parse(stdout) as Manifest;
}

/** A package file's hash, as npm gives it. */
export const integrityOf = (bytes: Buffer): string => `sha512-${createHash("sha512").update(bytes).digest("base64")}`;

/** What npm has of each package now. */
export async function onNpm(names: readonly string[]): Promise<Map<string, Found>> {
  const found = names.map(async (name): Promise<[string, Found]> => {
    const response = await fetch(`${NPM}/${name}`, { headers: { "cache-control": "no-cache" } });
    if (response.status === 404) return [name, undefined];
    if (!response.ok) throw new Error(`npm answered ${response.status} about ${name}`);
    const { versions = {} } = (await response.json()) as { versions?: Record<string, { dist: { integrity: string } }> };
    return [name, Object.fromEntries(Object.entries(versions).map(([v, { dist }]) => [v, dist.integrity]))];
  });
  return new Map(await Promise.all(found));
}

export interface Registry {
  url: string;
  close(): void;
}

export async function serve(dir: string): Promise<Registry> {
  const files = readdirSync(dir).filter((f) => f.endsWith(".tgz"));
  const packages = new Map(files.map((file) => [manifestIn(dir, file).name, file]));
  const server = createServer((request, response) => {
    const path = decodeURIComponent(request.url ?? "/").replace(/\?.*$/s, "").slice(1);
    const file = packages.get(path);
    if (file !== undefined) {
      const manifest = manifestIn(dir, file);
      const bytes = readFileSync(join(dir, file));
      const dist = {
        tarball: `http://${request.headers.host}/-files/${file}`,
        integrity: integrityOf(bytes),
        shasum: createHash("sha1").update(bytes).digest("hex"),
      };
      const { name, version } = manifest;
      response.setHeader("content-type", "application/json");
      response.end(JSON.stringify({ name, "dist-tags": { latest: version }, versions: { [version]: { ...manifest, dist } } }));
    } else if (files.some((f) => path === `-files/${f}`)) {
      response.setHeader("content-type", "application/octet-stream");
      response.end(readFileSync(join(dir, path.slice("-files/".length))));
    } else {
      response.writeHead(302, { location: `${NPM}${request.url}` }).end();
    }
  });
  await new Promise<void>((listening) => server.listen(0, "127.0.0.1", listening));
  return {
    url: `http://127.0.0.1:${(server.address() as AddressInfo).port}/`,
    close: () => {
      server.close();
      server.closeAllConnections();
    },
  };
}
