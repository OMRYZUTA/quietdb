-- Sample data for local development (PostgreSQL and CockroachDB).
DROP SCHEMA IF EXISTS shop CASCADE;
CREATE SCHEMA shop;

CREATE TABLE shop.customers (
  id INT PRIMARY KEY,
  email VARCHAR(200) NOT NULL UNIQUE,
  full_name VARCHAR(120) NOT NULL,
  country CHAR(2),
  is_vip BOOLEAN NOT NULL DEFAULT FALSE,
  preferences JSONB,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE shop.products (
  id INT PRIMARY KEY,
  sku VARCHAR(40) NOT NULL UNIQUE,
  title VARCHAR(200) NOT NULL,
  price_cents INT NOT NULL,
  description TEXT
);

CREATE TABLE shop.orders (
  id BIGINT PRIMARY KEY,
  customer_id INT NOT NULL REFERENCES shop.customers (id),
  status VARCHAR(20) NOT NULL DEFAULT 'pending',
  total_cents BIGINT NOT NULL,
  placed_at TIMESTAMPTZ NOT NULL,
  note TEXT
);
CREATE INDEX orders_customer_idx ON shop.orders (customer_id);
CREATE INDEX orders_status_placed_idx ON shop.orders (status, placed_at);

CREATE TABLE shop.order_items (
  order_id BIGINT NOT NULL REFERENCES shop.orders (id),
  line_no INT NOT NULL,
  product_id INT NOT NULL REFERENCES shop.products (id),
  quantity INT NOT NULL,
  PRIMARY KEY (order_id, line_no)
);

CREATE TABLE shop.audit_log (
  happened_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  message TEXT
);

CREATE VIEW shop.vip_customers AS
  SELECT id, email, full_name FROM shop.customers WHERE is_vip;

INSERT INTO shop.customers (id, email, full_name, country, is_vip, preferences, created_at)
SELECT i,
       'customer' || i || '@example.com',
       (ARRAY['Ada','Grace','Linus','Margaret','Ken','Barbara','Dennis','Frances'])[1 + i % 8] || ' ' ||
       (ARRAY['Lovelace','Hopper','Torvalds','Hamilton','Thompson','Liskov','Ritchie','Allen'])[1 + floor(i / 8.0)::INT % 8],
       (ARRAY['US','IL','DE','FR','GB','JP',NULL])[1 + i % 7],
       i % 11 = 0,
       CASE WHEN i % 5 = 0 THEN ('{"newsletter": true, "theme": "dark", "tier": ' || (i % 3) || '}')::JSONB END,
       TIMESTAMPTZ '2024-01-01 00:00:00+00' + (i || ' hours')::INTERVAL
FROM generate_series(1, 2000) AS g(i);

INSERT INTO shop.products (id, sku, title, price_cents, description)
SELECT i, 'SKU-' || lpad(i::TEXT, 5, '0'), 'Product ' || i, 199 + (i * 37) % 9800,
       CASE WHEN i % 4 = 0 THEN 'Line one' || chr(10) || 'line two, with "quotes" and a | pipe' END
FROM generate_series(1, 300) AS g(i);

INSERT INTO shop.orders (id, customer_id, status, total_cents, placed_at, note)
SELECT i, 1 + (i * 7) % 2000,
       (ARRAY['pending','paid','shipped','refunded'])[1 + i % 4],
       500 + (i * 131) % 50000,
       TIMESTAMPTZ '2025-01-01 00:00:00+00' + (i || ' minutes')::INTERVAL,
       CASE WHEN i % 9 = 0 THEN 'gift' END
FROM generate_series(1, 50000) AS g(i);

INSERT INTO shop.order_items (order_id, line_no, product_id, quantity)
SELECT o, l, 1 + (o * l) % 300, 1 + (o + l) % 3
FROM generate_series(1, 50000) AS g(o), generate_series(1, 2) AS h(l);

INSERT INTO shop.audit_log (message) VALUES ('seeded'), ('no primary key here');
