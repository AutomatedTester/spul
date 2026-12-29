-- Up Migration
CREATE TABLE returns (
  id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  order_number integer NOT NULL,
  email text NOT NULL,
  reason text NOT NULL CHECK (reason IN ('damaged', 'unwanted', 'wrong_item')),
  status text NOT NULL DEFAULT 'label_pending' CHECK (status IN ('label_pending', 'awaiting_parcel', 'received')),
  label_url text,
  created_at timestamptz NOT NULL DEFAULT now(),
  received_at timestamptz
);

-- An order has one return under way at a time.
CREATE UNIQUE INDEX returns_open_order ON returns (order_number) WHERE status <> 'received';

CREATE TABLE return_items (
  return_id integer NOT NULL REFERENCES returns ON DELETE CASCADE,
  sku text NOT NULL,
  quantity integer NOT NULL CHECK (quantity > 0),
  PRIMARY KEY (return_id, sku)
);

-- Down Migration
DROP TABLE return_items;
DROP TABLE returns;
