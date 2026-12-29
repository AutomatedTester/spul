import { Body, Controller, Get, HttpCode, Param, ParseIntPipe, Post, Query, Res } from '@nestjs/common';
import type { Response } from 'express';
import { CreateReturnDto } from './dto/create-return.dto.js';
import { FindReturnsDto } from './dto/find-returns.dto.js';
import { ReturnDto } from './dto/return.dto.js';
import { ReturnsService } from './returns.service.js';

@Controller('returns')
export class ReturnsController {
  constructor(private readonly returns: ReturnsService) {}

  @Post()
  async create(@Body() asked: CreateReturnDto, @Res({ passthrough: true }) response: Response): Promise<ReturnDto> {
    const created = await this.returns.create(asked);
    response.location(`/returns/${created.id}`);
    return ReturnDto.from(created);
  }

  @Get()
  async find(@Query() { order }: FindReturnsDto): Promise<{ returns: ReturnDto[] }> {
    const found = await this.returns.find(order);
    return { returns: found.map(ReturnDto.from) };
  }

  @Get(':id')
  async findOne(@Param('id', ParseIntPipe) id: number): Promise<ReturnDto> {
    return ReturnDto.from(await this.returns.findOne(id));
  }

  @Post(':id/label')
  @HttpCode(200)
  async label(@Param('id', ParseIntPipe) id: number): Promise<ReturnDto> {
    return ReturnDto.from(await this.returns.bookLabel(id));
  }

  @Post(':id/received')
  @HttpCode(200)
  async received(@Param('id', ParseIntPipe) id: number): Promise<ReturnDto> {
    return ReturnDto.from(await this.returns.receive(id));
  }
}
