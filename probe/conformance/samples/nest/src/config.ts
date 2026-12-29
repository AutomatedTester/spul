import { plainToInstance } from 'class-transformer';
import { IsInt, IsNotEmpty, IsString, IsUrl, validateSync } from 'class-validator';

class Config {
  @IsInt()
  PORT: number = 4021;

  @IsString()
  @IsNotEmpty()
  DATABASE_URL: string;

  @IsUrl({ require_tld: false, require_protocol: true })
  CARRIER_URL: string = 'https://api.parcels.example';

  @IsString()
  CARRIER_KEY: string = 'test-key';
}

/** Stops the app from starting on a configuration it cannot run with. */
export function validate(env: Record<string, unknown>): Config {
  const config = plainToInstance(Config, env, { enableImplicitConversion: true, exposeDefaultValues: true });
  const errors = validateSync(config);
  if (errors.length) throw new Error(errors.flatMap(({ constraints }) => Object.values(constraints ?? {})).join('\n'));
  return config;
}
