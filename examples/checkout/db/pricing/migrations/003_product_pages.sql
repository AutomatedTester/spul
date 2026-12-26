-- What a product's own page needs: its address and what it says.
ALTER TABLE products ADD COLUMN slug text UNIQUE CHECK (slug ~ '^[a-z0-9]+(-[a-z0-9]+)*$');
ALTER TABLE products ADD COLUMN description text;

UPDATE products SET slug = 'house-blend-beans', description = 'Chocolate and hazelnut, roasted in small batches every Tuesday.' WHERE sku = 'BEANS-250';
UPDATE products SET slug = 'enamel-mug', description = 'Holds 350 ml, survives a campfire, and chips with character.' WHERE sku = 'MUG';
UPDATE products SET slug = 'paper-filters', description = 'Unbleached cones for one to four cups.' WHERE sku = 'FILTERS-100';
UPDATE products SET slug = 'hand-grinder', description = 'Steel burrs, eighteen settings, and no batteries.' WHERE sku = 'GRINDER';

ALTER TABLE products ALTER COLUMN slug SET NOT NULL;
ALTER TABLE products ALTER COLUMN description SET NOT NULL;
