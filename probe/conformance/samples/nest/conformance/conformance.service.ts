import { readFileSync } from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import net from 'node:net';
import { text } from 'node:stream/consumers';
import { HttpService } from '@nestjs/axios';
import { BadGatewayException, Injectable, Optional } from '@nestjs/common';
import { firstValueFrom, map } from 'rxjs';
import { DataSource } from 'typeorm';

export interface Job {
  queued(): void;
  cancelled(): void;
  run<T>(fn: () => Promise<T>): Promise<T>;
}

interface Probe {
  declare(id: string): () => void;
  job(queue: string, kind: string, id: string): Job;
}

@Injectable()
export class ConformanceService {
  /** What the probe adds, where it is loaded. */
  readonly probe = (globalThis as { __spulService?: Probe }).__spulService;
  private readonly declared = new Map<string, () => void>();

  constructor(
    private readonly http: HttpService,
    @Optional() private readonly database?: DataSource,
  ) {}

  async call(target: string, via?: string): Promise<string> {
    if (!via) return firstValueFrom(this.http.get<string>(target, { responseType: 'text' }).pipe(map(({ data }) => data)));
    const secure = target.startsWith('https:');
    const own = () => (secure ? new https.Agent({ ca: readFileSync(process.env.OTHER_CA!) }) : new http.Agent());
    const answer = await new Promise<http.IncomingMessage>((resolve, reject) => {
      (secure ? https : http).get(target, via === 'own' ? { agent: own() } : {}, resolve).on('error', reject);
    });
    return text(answer);
  }

  async connect(host: string, port: number): Promise<string> {
    return new Promise((resolve, reject) => {
      const socket = net.connect(port, host, () => {
        socket.destroy();
        resolve('connected');
      });
      socket.on('error', (error) => reject(new BadGatewayException(error.message)));
    });
  }

  declare(id: string): void {
    this.declared.set(id, this.probe?.declare(id) ?? (() => {}));
  }

  end(id: string): void {
    this.declared.get(id)?.();
  }

  async query(): Promise<{ selected: number; updated: number }> {
    const selected = await this.database!.query<unknown[]>(
      `SELECT id, name
         FROM items
        WHERE id > $1`,
      [1],
    );
    const [, updated] = await this.database!.query<[unknown[], number]>(
      `UPDATE items
          SET name = name
        WHERE id <= $1`,
      [2],
    );
    return { selected: selected.length, updated };
  }

  async sleep(seconds: number): Promise<void> {
    await this.database!.query('SELECT pg_sleep($1)', [seconds]);
  }
}
