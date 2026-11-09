#!/bin/sh
# Create a small, entirely fictional shop database for the README demo.
#
#   sh docs/demo/make-demo-db.sh /tmp/demo.db
#
# The output is deterministic: every value is derived from row numbers, so
# running the script twice produces the same data. All names, emails and
# addresses are made up (emails use the reserved example.com domain).
set -eu

if [ $# -ne 1 ]; then
    echo "usage: $0 path/to/demo.db" >&2
    exit 2
fi

db=$1
if ! command -v sqlite3 >/dev/null 2>&1; then
    echo "error: the sqlite3 command-line tool is required" >&2
    exit 1
fi
rm -f "$db"

sqlite3 "$db" <<'SQL'
BEGIN;

CREATE TABLE customers (
    id          INTEGER PRIMARY KEY,
    name        TEXT    NOT NULL,
    email       TEXT    NOT NULL UNIQUE,
    country     TEXT    NOT NULL,
    signed_up   TEXT    NOT NULL,           -- ISO date
    newsletter  INTEGER NOT NULL DEFAULT 0, -- boolean
    phone       TEXT                        -- often NULL
);

CREATE TABLE products (
    id          INTEGER PRIMARY KEY,
    sku         TEXT    NOT NULL UNIQUE,
    name        TEXT    NOT NULL,
    category    TEXT    NOT NULL,
    price       REAL    NOT NULL,
    stock       INTEGER NOT NULL,
    attributes  TEXT                        -- JSON
);

CREATE TABLE orders (
    id          INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES customers(id),
    status      TEXT    NOT NULL,
    ordered_at  TEXT    NOT NULL,           -- ISO timestamp
    shipped_at  TEXT,                       -- NULL until shipped
    shipping    TEXT                        -- JSON address
);

CREATE TABLE order_items (
    order_id    INTEGER NOT NULL REFERENCES orders(id),
    product_id  INTEGER NOT NULL REFERENCES products(id),
    quantity    INTEGER NOT NULL,
    unit_price  REAL    NOT NULL,
    PRIMARY KEY (order_id, product_id)
);

CREATE INDEX orders_customer ON orders(customer_id);
CREATE INDEX order_items_product ON order_items(product_id);

CREATE VIEW order_totals AS
SELECT o.id AS order_id,
       c.name AS customer,
       o.status,
       o.ordered_at,
       round(sum(i.quantity * i.unit_price), 2) AS total
FROM orders o
JOIN customers c ON c.id = o.customer_id
JOIN order_items i ON i.order_id = o.id
GROUP BY o.id;

-- Customers: 60 fictional people built from two name lists.
CREATE TEMP TABLE first_names (i INTEGER PRIMARY KEY, v TEXT);
INSERT INTO first_names (v) VALUES
    ('Ada'), ('Bruno'), ('Clara'), ('Dmitri'), ('Elena'), ('Felix'),
    ('Greta'), ('Hugo'), ('Ines'), ('Jonas'), ('Kaia'), ('Leon');
CREATE TEMP TABLE last_names (i INTEGER PRIMARY KEY, v TEXT);
INSERT INTO last_names (v) VALUES
    ('Moreau'), ('Lindqvist'), ('Okafor'), ('Tanaka'), ('Varga');
CREATE TEMP TABLE countries (i INTEGER PRIMARY KEY, v TEXT, city TEXT);
INSERT INTO countries (v, city) VALUES
    ('FR', 'Lyon'), ('DE', 'Leipzig'), ('SE', 'Uppsala'), ('JP', 'Sapporo'),
    ('NG', 'Ibadan'), ('PT', 'Porto'), ('CA', 'Halifax');

WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60)
INSERT INTO customers (id, name, email, country, signed_up, newsletter, phone)
SELECT n.i,
       f.v || ' ' || l.v,
       lower(f.v) || '.' || lower(l.v) || '@example.com',
       c.v,
       date('2023-01-01', '+' || ((n.i * 37) % 600) || ' days'),
       (n.i % 3 = 0),
       CASE WHEN n.i % 4 = 0 THEN NULL
            ELSE '+00 555 ' || printf('%04d', (n.i * 7919) % 10000) END
FROM n
JOIN first_names f ON f.i = ((n.i - 1) % 12) + 1
JOIN last_names  l ON l.i = (((n.i - 1) / 12) % 5) + 1
JOIN countries   c ON c.i = ((n.i * 3) % 7) + 1;

-- Products: 24 items with a JSON attributes column.
INSERT INTO products (id, sku, name, category, price, stock, attributes) VALUES
    (1,  'MUG-001', 'Ceramic mug',          'kitchen',  12.50, 140, '{"color":"slate","capacity_ml":350,"dishwasher_safe":true}'),
    (2,  'MUG-002', 'Enamel camping mug',   'kitchen',  14.00,  85, '{"color":"cream","capacity_ml":400,"dishwasher_safe":false}'),
    (3,  'KNF-010', 'Chef knife 20 cm',     'kitchen',  64.90,  22, '{"steel":"VG-10","length_cm":20,"handle":"walnut"}'),
    (4,  'BRD-004', 'Oak cutting board',    'kitchen',  38.00,  40, '{"wood":"oak","size_cm":[40,28],"oiled":true}'),
    (5,  'TEA-100', 'Loose leaf sencha',    'pantry',    9.80, 300, '{"origin":"fictional estate","weight_g":100,"tags":["green","organic"]}'),
    (6,  'TEA-101', 'Smoked black tea',     'pantry',   11.20, 180, '{"weight_g":100,"tags":["black","smoky"]}'),
    (7,  'COF-200', 'Single origin beans',  'pantry',   16.50, 210, '{"roast":"medium","weight_g":250,"notes":["cocoa","plum"]}'),
    (8,  'COF-201', 'Espresso blend',       'pantry',   15.00, 260, '{"roast":"dark","weight_g":250,"notes":["caramel"]}'),
    (9,  'LMP-300', 'Desk lamp',            'home',     79.00,  18, '{"bulb":"LED","watts":8,"dimmable":true,"color":"black"}'),
    (10, 'LMP-301', 'Paper floor lamp',     'home',    119.00,   7, '{"bulb":"E27","height_cm":150,"dimmable":false}'),
    (11, 'BLK-400', 'Wool throw blanket',   'home',     89.00,  31, '{"material":"merino","size_cm":[130,170],"color":"rust"}'),
    (12, 'PLT-410', 'Terracotta planter',   'garden',   24.00,  64, '{"diameter_cm":18,"drainage":true}'),
    (13, 'SED-411', 'Herb seed kit',        'garden',   13.40, 120, '{"seeds":["basil","thyme","chives"],"organic":true}'),
    (14, 'GLV-412', 'Gardening gloves',     'garden',   17.90,  75, '{"sizes":["S","M","L"],"material":"nitrile"}'),
    (15, 'NTB-500', 'Dot grid notebook',    'stationery', 8.50, 400, '{"pages":160,"format":"A5","paper_gsm":100}'),
    (16, 'PEN-501', 'Fountain pen',         'stationery', 42.00, 36, '{"nib":"F","ink":"converter","color":"teal"}'),
    (17, 'INK-502', 'Ink bottle 50 ml',     'stationery', 11.00, 95, '{"color":"midnight blue","volume_ml":50}'),
    (18, 'BAG-600', 'Canvas tote bag',      'accessories', 19.00, 150, '{"material":"cotton canvas","volume_l":14}'),
    (19, 'BTL-601', 'Insulated bottle',     'accessories', 29.00, 88, '{"capacity_ml":750,"keeps_cold_h":24,"color":"forest"}'),
    (20, 'UMB-602', 'Compact umbrella',     'accessories', 26.50, 0,  '{"diameter_cm":96,"windproof":true}'),
    (21, 'CND-700', 'Beeswax candle',       'home',     15.50, 110, '{"burn_time_h":40,"scent":null}'),
    (22, 'SOP-701', 'Olive oil soap',       'home',      6.90, 230, '{"weight_g":120,"vegan":true}'),
    (23, 'TWL-702', 'Linen tea towel',      'kitchen',  12.00, 160, NULL),
    (24, 'GFT-999', 'Gift card',            'gifts',    50.00, 999, '{"digital":true,"expires_months":24}');

-- Orders: 240 orders spread over 2024.
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 240)
INSERT INTO orders (id, customer_id, status, ordered_at, shipped_at, shipping)
SELECT n.i,
       ((n.i * 17) % 60) + 1,
       CASE WHEN n.i % 23 = 0 THEN 'cancelled'
            WHEN n.i > 225    THEN 'pending'
            WHEN n.i % 7 = 0  THEN 'processing'
            ELSE 'shipped' END,
       datetime('2024-01-02 08:00:00',
                '+' || (n.i * 3 / 2) || ' days',
                '+' || ((n.i * 53) % 600) || ' minutes'),
       NULL,
       json_object(
           'name', c.name,
           'street', ((n.i * 13) % 180 + 1) || ' ' ||
                     CASE n.i % 4 WHEN 0 THEN 'Harbour Lane'
                                  WHEN 1 THEN 'Linden Street'
                                  WHEN 2 THEN 'Mill Road'
                                  ELSE 'Orchard Way' END,
           'city', co.city,
           'country', c.country,
           'gift', json(CASE WHEN n.i % 9 = 0 THEN 'true' ELSE 'false' END))
FROM n
JOIN customers c ON c.id = ((n.i * 17) % 60) + 1
JOIN countries co ON co.v = c.country;

UPDATE orders
SET shipped_at = datetime(ordered_at, '+' || (1 + id % 4) || ' days')
WHERE status = 'shipped';

-- Order items: 1 to 3 lines per order.
WITH RECURSIVE k(j) AS (SELECT 0 UNION ALL SELECT j + 1 FROM k WHERE j < 2)
INSERT INTO order_items (order_id, product_id, quantity, unit_price)
SELECT o.id,
       ((o.id * 7 + k.j * 11) % 24) + 1,
       1 + (o.id + k.j) % 3,
       p.price
FROM orders o
JOIN k ON k.j < 1 + (o.id % 3)
JOIN products p ON p.id = ((o.id * 7 + k.j * 11) % 24) + 1;

COMMIT;
VACUUM;
SQL

echo "created $db"
