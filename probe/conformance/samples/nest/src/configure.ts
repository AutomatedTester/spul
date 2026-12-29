import { type INestApplication, ValidationPipe } from '@nestjs/common';

/** What the app has in production and in its tests alike. */
export function configure(app: INestApplication): INestApplication {
  app.useGlobalPipes(new ValidationPipe({ transform: true, whitelist: true, forbidNonWhitelisted: true }));
  return app;
}
