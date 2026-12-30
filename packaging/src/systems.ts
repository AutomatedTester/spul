/** A system that Spul has a program for, and so a package. */
export interface System {
  /** The package is `@spul/<name>`. */
  name: string;
  /** What Rust calls it. */
  target: string;
  /** What npm goes by to choose the package. */
  os: "darwin" | "linux" | "win32";
  cpu: ("arm64" | "x64")[];
  libc?: ["glibc"];
}

export const systems: readonly System[] = [
  { name: "darwin-arm64", target: "aarch64-apple-darwin", os: "darwin", cpu: ["arm64"] },
  { name: "darwin-x64", target: "x86_64-apple-darwin", os: "darwin", cpu: ["x64"] },
  { name: "linux-arm64", target: "aarch64-unknown-linux-gnu", os: "linux", cpu: ["arm64"], libc: ["glibc"] },
  { name: "linux-x64", target: "x86_64-unknown-linux-gnu", os: "linux", cpu: ["x64"], libc: ["glibc"] },
  // Windows on arm64 runs x64 programs.
  { name: "win32-x64", target: "x86_64-pc-windows-msvc", os: "win32", cpu: ["x64", "arm64"] },
];

/** The package with the program for `system`. */
export const packageOf = (system: System): string => `@spul/${system.name}`;

/** The program's file, in the package's `bin`. */
export const programOf = (system: System): string => (system.os === "win32" ? "spul.exe" : "spul");
