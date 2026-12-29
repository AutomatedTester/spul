import { Column, CreateDateColumn, Entity, Index, OneToMany, PrimaryGeneratedColumn, type Relation } from 'typeorm';
import { ReturnItem } from './return-item.entity.js';

/** The largest number a Postgres integer holds. */
export const MAX_INT = 2_147_483_647;

export enum Reason {
  Damaged = 'damaged',
  Unwanted = 'unwanted',
  WrongItem = 'wrong_item',
}

export enum Status {
  LabelPending = 'label_pending',
  AwaitingParcel = 'awaiting_parcel',
  Received = 'received',
}

@Entity('returns')
// An order has one return under way at a time.
@Index('UQ_returns_open_order', ['order'], { unique: true, where: `status <> 'received'` })
export class Return {
  @PrimaryGeneratedColumn()
  id: number;

  @Column({ name: 'order_number', type: 'integer' })
  order: number;

  @Column()
  email: string;

  @Column({ type: 'enum', enum: Reason })
  reason: Reason;

  @Column({ type: 'enum', enum: Status, default: Status.LabelPending })
  status: Status;

  @Column({ name: 'label_url', type: 'varchar', nullable: true })
  labelUrl: string | null;

  @CreateDateColumn({ name: 'created_at', type: 'timestamptz' })
  createdAt: Date;

  @Column({ name: 'received_at', type: 'timestamptz', nullable: true })
  receivedAt: Date | null;

  @OneToMany(() => ReturnItem, (item) => item.return, { cascade: ['insert'] })
  items: Relation<ReturnItem[]>;
}
