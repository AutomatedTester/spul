// The names of other machines, which some clients look up themselves before
// they connect, as mail libraries do. A test must not depend on what the
// machine it runs on can look up, and Spul names a connection by its host.
// So each name gets an address of its own that is no machine's, and a
// connection to that address is one to the name.

import dns, { type LookupAddress } from "node:dns";
import net from "node:net";
import os from "node:os";
import { isHere } from "./outside.ts";

const names = new Map<string, string>();

/** The host that an address given for a name stands for; any other is itself. */
export function named(host: string): string {
  return names.get(host) ?? host;
}

/** The same address for a name in every run, in the range kept for tests of networks (RFC 2544). */
function addressOf(host: string): string {
  const name = host.toLowerCase();
  let at = 0;
  for (const char of name) at = (Math.imul(at, 31) + char.charCodeAt(0)) >>> 0;
  for (; ; at++) {
    const address = `198.${18 + ((at >>> 16) & 1)}.${(at >>> 8) & 255}.${at & 255}`;
    const has = names.get(address);
    if (has === undefined) names.set(address, name);
    if (has === undefined || has === name) return address;
  }
}

type Done = (error: Error | null, ...found: unknown[]) => void;
type Args = [host: string, ...rest: unknown[]];

const isOther = (host: unknown): host is string =>
  typeof host === "string" && host !== "" && !net.isIP(host) && !isHere(host) && host.toLowerCase() !== os.hostname().toLowerCase();

const failed = (syscall: string, code: string, hostname: string) =>
  Object.assign(new Error(`${syscall} ${code} ${hostname}`), { code, syscall, hostname });

/** What `lookup` finds, or its error. */
function lookedUp(host: string, given: unknown): Error | LookupAddress[] {
  const family = typeof given === "number" ? given : (given as { family?: number | string } | undefined)?.family;
  if (family === 6 || family === "IPv6") return failed("getaddrinfo", "ENOTFOUND", host);
  return [{ address: addressOf(host), family: 4 }];
}

/** What `resolve4` and its like find: as with a host of one IPv4 address. */
function resolved(kind: unknown, host: string, options: unknown): Error | unknown[] {
  if (kind !== "A") return failed(`query${kind as string}`, "ENODATA", host);
  const address = addressOf(host);
  return [(options as { ttl?: boolean } | undefined)?.ttl ? { address, ttl: 60 } : address];
}

/** Which record a method asks for, when it is one this answers. */
function recordOf(method: string, rest: unknown[]): string | undefined {
  if (method !== "resolve") return method === "resolve4" ? "A" : "AAAA";
  const kind = typeof rest[0] === "string" ? rest[0] : "A";
  return kind === "A" || kind === "AAAA" ? kind : undefined;
}

type Methods = Record<string, (this: unknown, ...args: Args) => unknown>;

export function installNames(): void {
  const lookup = dns.lookup as (...args: unknown[]) => void;
  dns.lookup = Object.assign(function (...args: Args) {
    const [host, given] = args;
    const done = args.at(-1);
    if (!isOther(host) || typeof done !== "function") return lookup(...args);
    const found = lookedUp(host, given);
    process.nextTick(() => {
      if (found instanceof Error) (done as Done)(found);
      else if ((given as { all?: boolean } | null)?.all) (done as Done)(null, found);
      else (done as Done)(null, found[0]!.address, found[0]!.family);
    });
  }, dns.lookup) as unknown as typeof dns.lookup;

  const promised = dns.promises as unknown as Methods;
  const lookupPromised = promised.lookup!;
  promised.lookup = async function (...args) {
    const [host, given] = args;
    if (!isOther(host)) return lookupPromised.apply(this, args);
    const found = lookedUp(host, given);
    if (found instanceof Error) throw found;
    return (given as { all?: boolean } | undefined)?.all ? found : found[0];
  };

  for (const method of ["resolve", "resolve4", "resolve6"]) {
    for (const holder of [dns, dns.Resolver.prototype] as unknown as Methods[]) {
      const own = holder[method]!;
      holder[method] = function (...args) {
        const [host, ...rest] = args;
        const kind = recordOf(method, rest);
        const done = rest.at(-1);
        if (!kind || !isOther(host) || typeof done !== "function") return own.apply(this, args);
        const found = resolved(kind, host, rest[0]);
        process.nextTick(() => (found instanceof Error ? (done as Done)(found) : (done as Done)(null, found)));
        return {};
      };
    }
    for (const holder of [promised, dns.promises.Resolver.prototype as unknown as Methods]) {
      const own = holder[method]!;
      holder[method] = async function (...args) {
        const [host, ...rest] = args;
        const kind = recordOf(method, rest);
        if (!kind || !isOther(host)) return own.apply(this, args);
        const found = resolved(kind, host, rest[0]);
        if (found instanceof Error) throw found;
        return found;
      };
    }
  }
}
