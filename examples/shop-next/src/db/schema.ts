import { relations, sql } from "drizzle-orm";
import {
  check,
  index,
  integer,
  pgTable,
  primaryKey,
  smallint,
  text,
  timestamp,
  unique,
  uuid,
} from "drizzle-orm/pg-core";

// Amounts are whole pence. No column takes its time from the database: every
// timestamp is written by the application, from its own clock.
const at = () => timestamp({ withTimezone: true, mode: "date" });

export const products = pgTable("products", {
  id: integer().primaryKey().generatedAlwaysAsIdentity(),
  slug: text().notNull().unique(),
  sku: text().notNull().unique(),
  name: text().notNull(),
  description: text().notNull(),
  price: integer().notNull(),
  /** Where it stands in the catalogue. */
  position: smallint().notNull(),
});

/** A code can have several tiers; the highest one a subtotal reaches applies. */
export const discountTiers = pgTable(
  "discount_tiers",
  {
    code: text().notNull(),
    minimumSubtotal: integer().notNull(),
    percent: smallint().notNull(),
  },
  (t) => [primaryKey({ columns: [t.code, t.minimumSubtotal] })],
);

export const customers = pgTable("customers", {
  id: integer().primaryKey().generatedAlwaysAsIdentity(),
  name: text().notNull(),
  email: text().notNull().unique(),
});

export const cards = pgTable(
  "cards",
  {
    id: integer().primaryKey().generatedAlwaysAsIdentity(),
    customerId: integer()
      .notNull()
      .references(() => customers.id, { onDelete: "cascade" }),
    brand: text().notNull(),
    last4: text().notNull(),
    expiryMonth: smallint().notNull(),
    expiryYear: smallint().notNull(),
  },
  (t) => [index().on(t.customerId)],
);

export const baskets = pgTable("baskets", {
  id: uuid().primaryKey(),
  discountCode: text(),
  createdAt: at().notNull(),
});

export const basketLines = pgTable(
  "basket_lines",
  {
    /** Also the order the lines were added in. */
    id: integer().primaryKey().generatedAlwaysAsIdentity(),
    basketId: uuid()
      .notNull()
      .references(() => baskets.id, { onDelete: "cascade" }),
    productId: integer()
      .notNull()
      .references(() => products.id),
    quantity: smallint().notNull(),
  },
  (t) => [
    unique().on(t.basketId, t.productId),
    check("basket_lines_quantity", sql`${t.quantity} between 1 and 99`),
  ],
);

export const orders = pgTable(
  "orders",
  {
    number: integer()
      .primaryKey()
      .generatedAlwaysAsIdentity({ startWith: 1001 }),
    customerId: integer()
      .notNull()
      .references(() => customers.id),
    /** The basket it was placed from, which is gone by then. One basket makes one order. */
    basketId: uuid().notNull().unique(),
    placedAt: at().notNull(),

    subtotal: integer().notNull(),
    discountCode: text(),
    discountPercent: smallint(),
    discount: integer().notNull(),
    vat: integer().notNull(),
    total: integer().notNull(),

    paidWith: text().notNull(),
    deliveryName: text().notNull(),
    deliveryAddress: text().notNull(),
    deliveryTown: text().notNull(),
    deliveryPostcode: text().notNull(),

    receiptSentAt: at(),
  },
  (t) => [index().on(t.customerId, t.number)],
);

/** What was bought, as it was named and priced on the day. */
export const orderLines = pgTable(
  "order_lines",
  {
    id: integer().primaryKey().generatedAlwaysAsIdentity(),
    orderNumber: integer()
      .notNull()
      .references(() => orders.number, { onDelete: "cascade" }),
    sku: text().notNull(),
    name: text().notNull(),
    price: integer().notNull(),
    quantity: smallint().notNull(),
  },
  (t) => [index().on(t.orderNumber)],
);

export const basketRelations = relations(baskets, ({ many }) => ({
  lines: many(basketLines),
}));

export const basketLineRelations = relations(basketLines, ({ one }) => ({
  basket: one(baskets, {
    fields: [basketLines.basketId],
    references: [baskets.id],
  }),
  product: one(products, {
    fields: [basketLines.productId],
    references: [products.id],
  }),
}));

export const customerRelations = relations(customers, ({ many }) => ({
  cards: many(cards),
}));

export const cardRelations = relations(cards, ({ one }) => ({
  customer: one(customers, {
    fields: [cards.customerId],
    references: [customers.id],
  }),
}));

export const orderRelations = relations(orders, ({ one, many }) => ({
  customer: one(customers, {
    fields: [orders.customerId],
    references: [customers.id],
  }),
  lines: many(orderLines),
}));

export const orderLineRelations = relations(orderLines, ({ one }) => ({
  order: one(orders, {
    fields: [orderLines.orderNumber],
    references: [orders.number],
  }),
}));
