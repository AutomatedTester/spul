import type { INestApplication } from '@nestjs/common';
import { Test } from '@nestjs/testing';
import request from 'supertest';
import type { App } from 'supertest/types.js';
import { configure } from '../src/configure.js';
import { ReturnsController } from '../src/returns/returns.controller.js';
import { ReturnsService } from '../src/returns/returns.service.js';

describe('/returns', () => {
  let app: INestApplication<App>;

  beforeAll(async () => {
    const module = await Test.createTestingModule({
      controllers: [ReturnsController],
      providers: [{ provide: ReturnsService, useValue: {} }],
    }).compile();
    app = configure(module.createNestApplication()) as INestApplication<App>;
    await app.init();
  });
  afterAll(() => app.close());

  it('says each thing that is wrong with a return', async () => {
    const item = { sku: 'MUG', quantity: 0 };
    const answer = await request(app.getHttpServer())
      .post('/returns')
      .send({ order: 0, email: 'sam', reason: 'bored', items: [item, item] })
      .expect(400);
    const { message } = answer.body as { message: string[] };
    for (const word of ['order', 'email', 'reason', 'each product can be listed once', 'quantity']) {
      expect(message.some((line) => line.includes(word))).toBe(true);
    }
  });

  it('takes no id that is no number', () => request(app.getHttpServer()).get('/returns/seven').expect(400));
});
