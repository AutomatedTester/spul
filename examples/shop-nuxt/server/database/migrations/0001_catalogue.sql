INSERT INTO "products" ("sku", "slug", "name", "description", "unit_cents") VALUES
  ('BEANS-250', 'house-blend-beans', 'House blend beans, 250 g', 'Chocolate and hazelnut, roasted in small batches every Tuesday.', 850),
  ('MUG', 'enamel-mug', 'Enamel mug', 'Holds 350 ml, survives a campfire, and chips with character.', 1200),
  ('FILTERS-100', 'paper-filters', 'Paper filters, pack of 100', 'Unbleached cones for one to four cups.', 450),
  ('GRINDER', 'hand-grinder', 'Hand grinder', 'Steel burrs, eighteen settings, and no batteries.', 3995);
--> statement-breakpoint
INSERT INTO "discount_tiers" ("code", "from_cents", "percent") VALUES
  ('WELCOME10', 0, 10),
  ('BULK', 5000, 5),
  ('BULK', 10000, 10);
--> statement-breakpoint
INSERT INTO "customers" ("name", "email") VALUES ('Sam Taylor', 'sam@example.com');
--> statement-breakpoint
INSERT INTO "cards" ("customer_id", "brand", "last4", "expiry_month", "expiry_year")
SELECT "customers"."id", "saved".*
FROM "customers", (VALUES
  ('Visa', '4242', 12, 2030),
  ('Mastercard', '4444', 8, 2028),
  ('Visa', '0005', 11, 2025)
) AS "saved" ("brand", "last4", "expiry_month", "expiry_year")
WHERE "customers"."email" = 'sam@example.com';
