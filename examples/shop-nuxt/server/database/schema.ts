import { sql } from 'drizzle-orm'
import {
  bigint,
  check,
  index,
  integer,
  pgTable,
  primaryKey,
  serial,
  text,
  timestamp,
  unique,
  uuid,
} from 'drizzle-orm/pg-core'

// Money is whole pence. Moments are set by the application, never by the
// database, so no column has now() for its default.
const moment = (name: string) => timestamp(name, { withTimezone: true })

export const customers = pgTable('customers', {
  id: serial().primaryKey(),
  name: text().notNull(),
  email: text().notNull().unique(),
})

export const cards = pgTable('cards', {
  id: serial().primaryKey(),
  customerId: integer('customer_id').notNull().references(() => customers.id),
  brand: text().notNull(),
  last4: text().notNull(),
  expiryMonth: integer('expiry_month').notNull(),
  expiryYear: integer('expiry_year').notNull(),
})

export const products = pgTable('products', {
  id: serial().primaryKey(),
  sku: text().notNull().unique(),
  slug: text().notNull().unique(),
  name: text().notNull(),
  description: text().notNull(),
  unitCents: integer('unit_cents').notNull(),
})

/** What a code takes off, from each subtotal up. */
export const discountTiers = pgTable('discount_tiers', {
  code: text().notNull(),
  fromCents: integer('from_cents').notNull(),
  percent: integer().notNull(),
}, table => [primaryKey({ columns: [table.code, table.fromCents] })])

export const baskets = pgTable('baskets', {
  id: uuid().primaryKey(),
  customerId: integer('customer_id').notNull().references(() => customers.id),
  code: text(),
  createdAt: moment('created_at').notNull(),
})

export const basketItems = pgTable('basket_items', {
  // In the order they were first added.
  id: bigint({ mode: 'number' }).primaryKey().generatedAlwaysAsIdentity(),
  basketId: uuid('basket_id').notNull().references(() => baskets.id, { onDelete: 'cascade' }),
  productId: integer('product_id').notNull().references(() => products.id),
  quantity: integer().notNull(),
}, table => [
  unique('basket_items_product').on(table.basketId, table.productId),
  check('basket_items_quantity', sql`${table.quantity} between 1 and 99`),
])

export const orders = pgTable('orders', {
  number: integer().primaryKey().generatedAlwaysAsIdentity({ startWith: 1001 }),
  // A basket is paid for once.
  basketId: uuid('basket_id').notNull().unique().references(() => baskets.id),
  customerId: integer('customer_id').notNull().references(() => customers.id),
  cardId: integer('card_id').notNull().references(() => cards.id),
  deliveryName: text('delivery_name').notNull(),
  deliveryAddress: text('delivery_address').notNull(),
  deliveryTown: text('delivery_town').notNull(),
  deliveryPostcode: text('delivery_postcode').notNull(),
  subtotalCents: integer('subtotal_cents').notNull(),
  discountCode: text('discount_code'),
  discountPercent: integer('discount_percent').notNull(),
  discountCents: integer('discount_cents').notNull(),
  vatCents: integer('vat_cents').notNull(),
  totalCents: integer('total_cents').notNull(),
  placedAt: moment('placed_at').notNull(),
  receiptSentAt: moment('receipt_sent_at'),
})

/** What was bought, as it was named and priced on the day. */
export const orderLines = pgTable('order_lines', {
  id: bigint({ mode: 'number' }).primaryKey().generatedAlwaysAsIdentity(),
  orderNumber: integer('order_number').notNull().references(() => orders.number),
  sku: text().notNull(),
  name: text().notNull(),
  quantity: integer().notNull(),
  unitCents: integer('unit_cents').notNull(),
}, table => [index('order_lines_order').on(table.orderNumber)])
