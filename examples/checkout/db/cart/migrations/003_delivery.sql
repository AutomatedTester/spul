-- Where an order goes: {name, address, town, postcode}. Null for an order
-- placed through a page that does not ask.
ALTER TABLE orders ADD COLUMN delivery jsonb;
