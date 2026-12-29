import { Module } from '@nestjs/common';
import { ConfigModule, ConfigService } from '@nestjs/config';
import { TypeOrmModule } from '@nestjs/typeorm';
import { validate } from './config.js';
import { options } from './data-source.js';
import { HealthModule } from './health/health.module.js';
import { ReturnsModule } from './returns/returns.module.js';

@Module({
  imports: [
    ConfigModule.forRoot({ isGlobal: true, cache: true, validate }),
    TypeOrmModule.forRootAsync({ inject: [ConfigService], useFactory: (config: ConfigService) => options(config.getOrThrow('DATABASE_URL')) }),
    ReturnsModule,
    HealthModule,
  ],
})
export class AppModule {}
