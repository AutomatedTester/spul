import { HttpModule } from '@nestjs/axios';
import { Module } from '@nestjs/common';
import { ConfigService } from '@nestjs/config';
import { CarrierService } from './carrier.service.js';

@Module({
  imports: [
    HttpModule.registerAsync({
      inject: [ConfigService],
      useFactory: (config: ConfigService) => ({
        baseURL: config.getOrThrow<string>('CARRIER_URL'),
        headers: { authorization: `Bearer ${config.getOrThrow<string>('CARRIER_KEY')}` },
        timeout: 5_000,
      }),
    }),
  ],
  providers: [CarrierService],
  exports: [CarrierService],
})
export class CarrierModule {}
