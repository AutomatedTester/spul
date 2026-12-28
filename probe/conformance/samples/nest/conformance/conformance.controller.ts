import { setTimeout as sleep } from 'node:timers/promises';
import { Body, Controller, Get, HttpCode, Post, Query, Res } from '@nestjs/common';
import type { Response } from 'express';
import { ConformanceService } from './conformance.service.js';

@Controller()
export class ConformanceController {
  constructor(private readonly service: ConformanceService) {}

  @Get('hello')
  hello(): string {
    return 'hello';
  }

  @Get('pid')
  pid(): string {
    return String(process.pid);
  }

  @Get('status')
  status(@Query('code') code: number, @Res() response: Response): void {
    response.status(code).send('status');
  }

  @Get('now')
  now(): object {
    return { now: Date.now(), monotonic: performance.now() };
  }

  @Get('random')
  random(): object {
    return { random: Math.random() };
  }

  @Get('later')
  async later(@Query('ms') ms: number): Promise<string> {
    await sleep(ms);
    return `later ${ms}`;
  }

  @Get('call')
  get(@Query('url') url: string, @Query('via') via?: string): Promise<string> {
    return this.service.call(url, via);
  }

  @Post('call')
  @HttpCode(200)
  post(@Body() url: string, @Query('via') via?: string): Promise<string> {
    return this.service.call(url, via);
  }

  @Get('connect')
  connect(@Query('host') host: string, @Query('port') port: number): Promise<string> {
    return this.service.connect(host, port);
  }

  @Get('declare')
  declare(@Query('id') id: string): string {
    this.service.declare(id);
    return 'declared';
  }

  @Get('end')
  end(@Query('id') id: string): string {
    this.service.end(id);
    return 'ended';
  }

  @Get('job')
  @HttpCode(202)
  job(@Query('id') id: string, @Query('ms') ms?: number, @Query('fail') fail?: string, @Query('cancel') cancel?: string): string {
    const job = this.service.probe?.job('jobs', 'send-receipt', id);
    job?.queued();
    const work = async () => {
      if (fail) throw new Error('boom');
    };
    setTimeout(() => {
      if (cancel) job?.cancelled();
      else (job ? job.run(work) : work()).catch(() => {});
    }, ms ?? 0);
    return 'queued';
  }

  @Get('query')
  query(): Promise<object> {
    return this.service.query();
  }

  @Get('sleep')
  async sleep(@Query('s') seconds: number): Promise<string> {
    await this.service.sleep(seconds);
    return 'slept';
  }
}
