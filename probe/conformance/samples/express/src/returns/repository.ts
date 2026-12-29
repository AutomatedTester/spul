import { DatabaseError, type Pool } from "pg";
import { HttpError } from "../errors.ts";
import type { NewReturn, Return } from "./schema.ts";

const SELECT = `
  SELECT r.id, r.order_number AS "order", r.email, r.reason, r.status, r.label_url, r.created_at, r.received_at,
         json_agg(json_build_object('sku', i.sku, 'quantity', i.quantity) ORDER BY i.sku) AS items
    FROM returns r
    JOIN return_items i ON i.return_id = r.id`;

const UNIQUE_VIOLATION = "23505";

export interface Returns {
  create(asked: NewReturn): Promise<Return>;
  find(id: number): Promise<Return | undefined>;
  list(order?: number): Promise<Return[]>;
  labelled(id: number, labelUrl: string): Promise<void>;
  /** Marks a return as received, and says whether it was waiting to be. */
  received(id: number): Promise<boolean>;
}

export class PostgresReturns implements Returns {
  readonly #pool: Pool;

  constructor(pool: Pool) {
    this.#pool = pool;
  }

  async create({ order, email, reason, items }: NewReturn): Promise<Return> {
    const client = await this.#pool.connect();
    let broken: Error | undefined;
    try {
      await client.query("BEGIN");
      const inserted = await client.query<{ id: number }>(
        "INSERT INTO returns (order_number, email, reason) VALUES ($1, $2, $3) RETURNING id",
        [order, email, reason],
      );
      const id = inserted.rows[0]!.id;
      await client.query("INSERT INTO return_items (return_id, sku, quantity) SELECT $1, * FROM unnest($2::text[], $3::int[])", [
        id,
        items.map((item) => item.sku),
        items.map((item) => item.quantity),
      ]);
      const created = await client.query<Return>(`${SELECT} WHERE r.id = $1 GROUP BY r.id`, [id]);
      await client.query("COMMIT");
      return created.rows[0]!;
    } catch (error) {
      // When the connection is what failed, there is nothing to roll back.
      broken = await client.query("ROLLBACK").then(() => undefined, (failure: Error) => failure);
      if (error instanceof DatabaseError && error.code === UNIQUE_VIOLATION) {
        throw new HttpError(409, "already_open", `Order ${order} already has a return under way.`);
      }
      throw error;
    } finally {
      client.release(broken);
    }
  }

  async find(id: number): Promise<Return | undefined> {
    const { rows } = await this.#pool.query<Return>(`${SELECT} WHERE r.id = $1::bigint GROUP BY r.id`, [id]);
    return rows[0];
  }

  async list(order?: number): Promise<Return[]> {
    const { rows } = await this.#pool.query<Return>(
      `${SELECT} WHERE $1::int IS NULL OR r.order_number = $1 GROUP BY r.id ORDER BY r.id DESC LIMIT 100`,
      [order ?? null],
    );
    return rows;
  }

  async labelled(id: number, labelUrl: string): Promise<void> {
    await this.#pool.query("UPDATE returns SET label_url = $2, status = 'awaiting_parcel' WHERE id = $1 AND status = 'label_pending'", [
      id,
      labelUrl,
    ]);
  }

  async received(id: number): Promise<boolean> {
    const { rowCount } = await this.#pool.query(
      "UPDATE returns SET status = 'received', received_at = now() WHERE id = $1 AND status = 'awaiting_parcel'",
      [id],
    );
    return rowCount === 1;
  }
}
