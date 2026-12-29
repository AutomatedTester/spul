import { HttpModule } from '@nestjs/axios';
import { Module } from '@nestjs/common';
import { ConformanceController } from './conformance.controller.js';
import { ConformanceService } from './conformance.service.js';

@Module({ imports: [HttpModule], controllers: [ConformanceController], providers: [ConformanceService] })
export class ConformanceModule {}
