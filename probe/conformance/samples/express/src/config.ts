import { z } from "zod";

const Config = z.object({
  PORT: z.coerce.number().int().default(4020),
  DATABASE_URL: z.string().min(1),
  CARRIER_URL: z.url().default("https://api.parcels.example"),
  CARRIER_KEY: z.string().default("test-key"),
  LOG_LEVEL: z.string().default("info"),
});

export type Config = z.infer<typeof Config>;

export function loadConfig(env: NodeJS.ProcessEnv = process.env): Config {
  const parsed = Config.safeParse(env);
  if (!parsed.success) throw new Error(`bad configuration:\n${z.prettifyError(parsed.error)}`);
  return parsed.data;
}
