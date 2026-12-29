import type { MigrationInterface, QueryRunner } from 'typeorm';

export class CreateReturns1767225600000 implements MigrationInterface {
  name = 'CreateReturns1767225600000';

  async up(queryRunner: QueryRunner): Promise<void> {
    await queryRunner.query(`CREATE TYPE "returns_reason_enum" AS ENUM('damaged', 'unwanted', 'wrong_item')`);
    await queryRunner.query(`CREATE TYPE "returns_status_enum" AS ENUM('label_pending', 'awaiting_parcel', 'received')`);
    await queryRunner.query(
      `CREATE TABLE "returns" (
        "id" SERIAL NOT NULL,
        "order_number" integer NOT NULL,
        "email" character varying NOT NULL,
        "reason" "returns_reason_enum" NOT NULL,
        "status" "returns_status_enum" NOT NULL DEFAULT 'label_pending',
        "label_url" character varying,
        "created_at" TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT now(),
        "received_at" TIMESTAMP WITH TIME ZONE,
        CONSTRAINT "PK_returns" PRIMARY KEY ("id")
      )`,
    );
    await queryRunner.query(`CREATE UNIQUE INDEX "UQ_returns_open_order" ON "returns" ("order_number") WHERE status <> 'received'`);
    await queryRunner.query(
      `CREATE TABLE "return_items" (
        "return_id" integer NOT NULL,
        "sku" character varying NOT NULL,
        "quantity" integer NOT NULL,
        CONSTRAINT "PK_return_items" PRIMARY KEY ("return_id", "sku"),
        CONSTRAINT "FK_return_items_return" FOREIGN KEY ("return_id") REFERENCES "returns"("id") ON DELETE CASCADE
      )`,
    );
  }

  async down(queryRunner: QueryRunner): Promise<void> {
    await queryRunner.query(`DROP TABLE "return_items"`);
    await queryRunner.query(`DROP TABLE "returns"`);
    await queryRunner.query(`DROP TYPE "returns_status_enum"`);
    await queryRunner.query(`DROP TYPE "returns_reason_enum"`);
  }
}
