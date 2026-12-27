import { BadGatewayException, ConflictException, Logger, NotFoundException } from '@nestjs/common';
import { Test } from '@nestjs/testing';
import { getRepositoryToken } from '@nestjs/typeorm';
import type { Mock } from 'vitest';
import { CarrierService } from '../carrier/carrier.service.js';
import { Reason, Return, Status } from './entities/return.entity.js';
import { ReturnsService } from './returns.service.js';

const stored = (status = Status.LabelPending) => ({ id: 7, order: 1001, status, items: [] }) as unknown as Return;

describe('ReturnsService', () => {
  let service: ReturnsService;
  let returns: Record<'create' | 'save' | 'findOne' | 'update', Mock>;
  let carrier: { bookLabel: Mock };

  beforeAll(() => Logger.overrideLogger(false));
  beforeEach(async () => {
    returns = {
      create: vi.fn((asked) => asked),
      save: vi.fn(async () => stored()),
      findOne: vi.fn(async () => stored()),
      update: vi.fn(async () => ({ affected: 1 })),
    };
    carrier = { bookLabel: vi.fn(async () => 'https://labels.example/7.pdf') };
    const module = await Test.createTestingModule({
      providers: [ReturnsService, { provide: getRepositoryToken(Return), useValue: returns }, { provide: CarrierService, useValue: carrier }],
    }).compile();
    service = module.get(ReturnsService);
  });

  const asked = { order: 1001, email: 'sam@example.com', reason: Reason.Damaged, items: [{ sku: 'MUG', quantity: 1 }] };

  it('stores the label the carrier books', async () => {
    await service.create(asked);
    expect(returns.update).toHaveBeenCalledWith(
      { id: 7, status: Status.LabelPending },
      { labelUrl: 'https://labels.example/7.pdf', status: Status.AwaitingParcel },
    );
  });

  it('keeps a return though the carrier is down', async () => {
    carrier.bookLabel.mockRejectedValue(new Error('down'));
    await expect(service.create(asked)).resolves.toMatchObject({ status: Status.LabelPending });
    await expect(service.bookLabel(7)).rejects.toThrow(BadGatewayException);
  });

  it('receives only a parcel that is awaited', async () => {
    returns.update.mockResolvedValue({ affected: 0 });
    await expect(service.receive(7)).rejects.toThrow(ConflictException);
    returns.findOne.mockResolvedValue(null);
    await expect(service.receive(8)).rejects.toThrow(NotFoundException);
  });
});
