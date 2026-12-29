import type { NextConfig } from "next";

const config: NextConfig = {
  reactStrictMode: true,
  // The lockfile here is this app's own, and not the one of a directory above.
  turbopack: { root: import.meta.dirname },
};

export default config;
