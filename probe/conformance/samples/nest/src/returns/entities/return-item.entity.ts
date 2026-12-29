import { Column, Entity, JoinColumn, ManyToOne, PrimaryColumn, type Relation } from 'typeorm';
import { Return } from './return.entity.js';

@Entity('return_items')
export class ReturnItem {
  @PrimaryColumn({ name: 'return_id', type: 'integer' })
  returnId: number;

  @PrimaryColumn()
  sku: string;

  @Column({ type: 'integer' })
  quantity: number;

  @ManyToOne(() => Return, (parent) => parent.items, { onDelete: 'CASCADE' })
  @JoinColumn({ name: 'return_id' })
  return: Relation<Return>;
}
