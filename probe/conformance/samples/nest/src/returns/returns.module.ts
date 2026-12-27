import { Module } from '@nestjs/common';
import { TypeOrmModule } from '@nestjs/typeorm';
import { CarrierModule } from '../carrier/carrier.module.js';
import { ReturnItem } from './entities/return-item.entity.js';
import { Return } from './entities/return.entity.js';
import { ReturnsController } from './returns.controller.js';
import { ReturnsService } from './returns.service.js';

@Module({
  imports: [TypeOrmModule.forFeature([Return, ReturnItem]), CarrierModule],
  controllers: [ReturnsController],
  providers: [ReturnsService],
})
export class ReturnsModule {}
