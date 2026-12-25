-- Sample data for local development (MySQL 8).
DROP DATABASE IF EXISTS shop;
CREATE DATABASE shop;
USE shop;

CREATE TABLE customers (
  id INT PRIMARY KEY,
  email VARCHAR(200) NOT NULL UNIQUE,
  full_name VARCHAR(120) NOT NULL,
  country CHAR(2),
  is_vip BOOLEAN NOT NULL DEFAULT FALSE,
  preferences JSON,
  created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE TABLE products (
  id INT PRIMARY KEY,
  sku VARCHAR(40) NOT NULL UNIQUE,
  title VARCHAR(200) NOT NULL,
  price_cents INT NOT NULL,
  description TEXT,
  thumbnail BLOB
);

CREATE TABLE orders (
  id BIGINT PRIMARY KEY,
  customer_id INT NOT NULL,
  status VARCHAR(20) NOT NULL DEFAULT 'pending',
  total_cents BIGINT NOT NULL,
  placed_at DATETIME NOT NULL,
  note TEXT,
  KEY orders_customer_idx (customer_id),
  KEY orders_status_placed_idx (status, placed_at),
  CONSTRAINT orders_customer_fk FOREIGN KEY (customer_id) REFERENCES customers (id)
);

CREATE TABLE audit_log (
  happened_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
  message TEXT
);

CREATE VIEW vip_customers AS SELECT id, email, full_name FROM customers WHERE is_vip;

SET SESSION cte_max_recursion_depth = 100000;

INSERT INTO customers (id, email, full_name, country, is_vip, preferences, created_at)
WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 2000)
SELECT i,
       CONCAT('customer', i, '@example.com'),
       CONCAT(ELT(1 + i % 8, 'Ada','Grace','Linus','Margaret','Ken','Barbara','Dennis','Frances'), ' ',
              ELT(1 + (i DIV 8) % 8, 'Lovelace','Hopper','Torvalds','Hamilton','Thompson','Liskov','Ritchie','Allen')),
       ELT(1 + i % 7, 'US','IL','DE','FR','GB','JP', NULL),
       i % 11 = 0,
       IF(i % 5 = 0, JSON_OBJECT('newsletter', TRUE, 'theme', 'dark', 'tier', i % 3), NULL),
       TIMESTAMP('2024-01-01') + INTERVAL i HOUR
FROM seq;

INSERT INTO products (id, sku, title, price_cents, description, thumbnail)
WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 300)
SELECT i, CONCAT('SKU-', LPAD(i, 5, '0')), CONCAT('Product ', i), 199 + (i * 37) % 9800,
       IF(i % 4 = 0, CONCAT('Line one', CHAR(10), 'line two, with "quotes" and a | pipe'), NULL),
       IF(i % 10 = 0, UNHEX('89504E470D0A1A0A'), NULL)
FROM seq;

INSERT INTO orders (id, customer_id, status, total_cents, placed_at, note)
WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < 50000)
SELECT i, 1 + (i * 7) % 2000, ELT(1 + i % 4, 'pending','paid','shipped','refunded'),
       500 + (i * 131) % 50000, TIMESTAMP('2025-01-01') + INTERVAL i MINUTE, IF(i % 9 = 0, 'gift', NULL)
FROM seq;

INSERT INTO audit_log (message) VALUES ('seeded'), ('no primary key here');
