import { BadGatewayException, ConflictException, Injectable, Logger, NotFoundException } from '@nestjs/common';
import { InjectRepository } from '@nestjs/typeorm';
import { QueryFailedError, Repository } from 'typeorm';
import { CarrierService } from '../carrier/carrier.service.js';
import type { CreateReturnDto } from './dto/create-return.dto.js';
import { MAX_INT, Return, Status } from './entities/return.entity.js';

const UNIQUE_VIOLATION = '23505';

@Injectable()
export class ReturnsService {
  private readonly logger = new Logger(ReturnsService.name);

  constructor(
    @InjectRepository(Return) private readonly returns: Repository<Return>,
    private readonly carrier: CarrierService,
  ) {}

  async create(asked: CreateReturnDto): Promise<Return> {
    const created = await this.returns.save(this.returns.create(asked)).catch((error: unknown) => {
      if (error instanceof QueryFailedError && (error.driverError as { code?: string }).code === UNIQUE_VIOLATION) {
        throw new ConflictException(`Order ${asked.order} already has a return under way.`);
      }
      throw error;
    });
    try {
      return await this.label(created);
    } catch (error) {
      // The customer's return stands: a label can be asked for later.
      this.logger.warn(`no label for return ${created.id}: ${String(error)}`);
      return this.findOne(created.id);
    }
  }

  find(order?: number): Promise<Return[]> {
    return this.returns.find({ where: order === undefined ? {} : { order }, relations: { items: true }, order: { id: 'DESC', items: { sku: 'ASC' } }, take: 100 });
  }

  async findOne(id: number): Promise<Return> {
    // No return has an id past what its column holds, and Postgres refuses to look for one.
    const found = id <= MAX_INT ? await this.returns.findOne({ where: { id }, relations: { items: true }, order: { items: { sku: 'ASC' } } }) : null;
    if (!found) throw new NotFoundException(`There is no return ${id}.`);
    return found;
  }

  async bookLabel(id: number): Promise<Return> {
    const found = await this.findOne(id);
    if (found.status !== Status.LabelPending) return found;
    try {
      return await this.label(found);
    } catch (error) {
      this.logger.warn(`no label for return ${id}: ${String(error)}`);
      throw new BadGatewayException('The carrier cannot book a label now. Try again later.');
    }
  }

  async receive(id: number): Promise<Return> {
    await this.findOne(id);
    const { affected } = await this.returns.update({ id, status: Status.AwaitingParcel }, { status: Status.Received, receivedAt: new Date() });
    if (!affected) throw new ConflictException(`Return ${id} is not waiting for a parcel.`);
    return this.findOne(id);
  }

  private async label(booked: Return): Promise<Return> {
    const labelUrl = await this.carrier.bookLabel(booked);
    await this.returns.update({ id: booked.id, status: Status.LabelPending }, { labelUrl, status: Status.AwaitingParcel });
    return this.findOne(booked.id);
  }
}
