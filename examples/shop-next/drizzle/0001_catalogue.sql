-- What the shop opens with: its products, its discount codes, and its one customer.
INSERT INTO "products" ("position", "slug", "sku", "name", "price", "description") VALUES
	(1, 'house-blend-beans', 'BEANS-250', 'House blend beans, 250 g', 850, 'Chocolate and hazelnut, roasted in small batches every Tuesday.'),
	(2, 'enamel-mug', 'MUG', 'Enamel mug', 1200, 'Holds 350 ml, survives a campfire, and chips with character.'),
	(3, 'paper-filters', 'FILTERS-100', 'Paper filters, pack of 100', 450, 'Unbleached cones for one to four cups.'),
	(4, 'hand-grinder', 'GRINDER', 'Hand grinder', 3995, 'Steel burrs, eighteen settings, and no batteries.');
--> statement-breakpoint
INSERT INTO "discount_tiers" ("code", "minimum_subtotal", "percent") VALUES
	('WELCOME10', 0, 10),
	('BULK', 5000, 5),
	('BULK', 10000, 10);
--> statement-breakpoint
INSERT INTO "customers" ("name", "email") VALUES ('Sam Taylor', 'sam@example.com');
--> statement-breakpoint
INSERT INTO "cards" ("customer_id", "brand", "last4", "expiry_month", "expiry_year")
SELECT "customers"."id", "card"."brand", "card"."last4", "card"."month", "card"."year"
FROM "customers", (VALUES
	(1, 'Visa', '4242', 12, 2030),
	(2, 'Mastercard', '4444', 8, 2028),
	(3, 'Visa', '0005', 11, 2025)
) AS "card" ("position", "brand", "last4", "month", "year")
WHERE "customers"."email" = 'sam@example.com'
ORDER BY "card"."position";
