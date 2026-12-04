//! Plans taken from real servers, kept as files beside the code, and the
//! tree expected for each: the whole tree, its shape, labels, figures and
//! which step is marked. A figure that changes from run to run (a time)
//! is in the captured file, not asked again of a server. (MariaDB's are
//! in [`super::mariadb`].)

use tablecli_core::{Dialect, Value};

use super::plan_text;

/// Postgres plans: `<version>-<statement>-<estimated|analyzed>.json` in
/// `postgres_plans/`, the output of `EXPLAIN (FORMAT JSON)` and
/// `EXPLAIN (ANALYZE, FORMAT JSON)` on Postgres 15.20 and 19.0 (the oldest
/// and newest the tests run on), on tables made for them:
///
/// ```sql
/// CREATE TABLE customers (id int PRIMARY KEY, name text, city text);
/// CREATE INDEX customers_city ON customers (city);
/// CREATE TABLE products (id int PRIMARY KEY, title text, price numeric(8,2));
/// CREATE TABLE orders (id int PRIMARY KEY, customer_id int NOT NULL REFERENCES customers,
///   placed date, total numeric(10,2));
/// CREATE INDEX orders_customer ON orders (customer_id);
/// CREATE TABLE order_lines (order_id int NOT NULL REFERENCES orders,
///   product_id int NOT NULL REFERENCES products, qty int, PRIMARY KEY (order_id, product_id));
/// CREATE TABLE events (id int, at date NOT NULL, kind text) PARTITION BY RANGE (at);
/// CREATE TABLE events_2025 PARTITION OF events FOR VALUES FROM ('2025-01-01') TO ('2026-01-01');
/// CREATE TABLE events_2026 PARTITION OF events FOR VALUES FROM ('2026-01-01') TO ('2027-01-01');
/// -- 2000 customers in 5 cities, 100 products, 20000 orders, 60000 order
/// -- lines, 30000 events; then VACUUM ANALYZE.
/// ```
///
/// Each statement ran with `max_parallel_workers_per_gather = 0` but the
/// parallel one, which ran with `parallel_setup_cost`,
/// `parallel_tuple_cost` and `min_parallel_table_scan_size` at 0:
///
/// - join3: `SELECT c.name, o.placed, l.qty FROM customers c JOIN orders o ON o.customer_id = c.id
///   JOIN order_lines l ON l.order_id = o.id WHERE c.city = 'north'` (hash joins)
/// - nestloop: `SELECT c.name, o.total FROM customers c JOIN orders o ON o.customer_id = c.id
///   WHERE c.id < 4`
/// - merge (`enable_hashjoin` and `enable_nestloop` off): `SELECT o.id, l.qty FROM orders o
///   JOIN order_lines l ON l.order_id = o.id WHERE o.total > 90`
/// - sortlimit: `SELECT id, total FROM orders ORDER BY total DESC, id LIMIT 5`
/// - aggregate: `SELECT customer_id, count(*), sum(total) FROM orders GROUP BY customer_id
///   HAVING count(*) > 9`
/// - indexscan: `SELECT * FROM orders WHERE id BETWEEN 100 AND 110`
/// - indexonly: `SELECT id FROM orders WHERE id < 50`
/// - bitmap: `SELECT * FROM orders WHERE customer_id IN (5, 6, 7, 8)`
/// - subplan: `SELECT c.name, (SELECT count(*) FROM orders o WHERE o.customer_id = c.id) AS n
///   FROM customers c WHERE c.id < 6`
/// - initplan: `SELECT id FROM orders WHERE total > (SELECT avg(total) + 45 FROM orders)`
/// - cte: `WITH big AS MATERIALIZED (SELECT customer_id, sum(total) AS spent FROM orders
///   GROUP BY customer_id) SELECT c.name, b.spent FROM big b JOIN customers c
///   ON c.id = b.customer_id WHERE b.spent > 600`
/// - union: `SELECT id FROM customers WHERE city = 'north' UNION ALL SELECT customer_id
///   FROM orders WHERE total > 96`
/// - window: `SELECT id, total, rank() OVER (PARTITION BY customer_id ORDER BY total DESC)
///   FROM orders WHERE customer_id < 20`
/// - parallel: `SELECT count(*) FROM order_lines WHERE qty = 3`
/// - neverran (analysed only): `SELECT c.name, o.total FROM customers c JOIN orders o
///   ON o.customer_id = c.id WHERE c.id = -1`
/// - update (estimated only): `UPDATE orders SET total = total + 1 WHERE id = 7
///   RETURNING id, total`
/// - partitioned: `SELECT kind, count(*) FROM events WHERE at >= '2025-11-01' GROUP BY kind`
mod postgres {
    use super::*;

    macro_rules! plan {
        ($name:literal) => {
            ($name, include_str!(concat!("postgres_plans/", $name)))
        };
    }

    const PLANS: &[(&str, &str)] = &[
        plan!("15-aggregate-analyzed.json"),
        plan!("15-aggregate-estimated.json"),
        plan!("15-bitmap-analyzed.json"),
        plan!("15-bitmap-estimated.json"),
        plan!("15-cte-analyzed.json"),
        plan!("15-cte-estimated.json"),
        plan!("15-indexonly-analyzed.json"),
        plan!("15-indexonly-estimated.json"),
        plan!("15-indexscan-analyzed.json"),
        plan!("15-indexscan-estimated.json"),
        plan!("15-initplan-analyzed.json"),
        plan!("15-initplan-estimated.json"),
        plan!("15-join3-analyzed.json"),
        plan!("15-join3-estimated.json"),
        plan!("15-merge-analyzed.json"),
        plan!("15-merge-estimated.json"),
        plan!("15-nestloop-analyzed.json"),
        plan!("15-nestloop-estimated.json"),
        plan!("15-neverran-analyzed.json"),
        plan!("15-parallel-analyzed.json"),
        plan!("15-parallel-estimated.json"),
        plan!("15-partitioned-analyzed.json"),
        plan!("15-partitioned-estimated.json"),
        plan!("15-sortlimit-analyzed.json"),
        plan!("15-sortlimit-estimated.json"),
        plan!("15-subplan-analyzed.json"),
        plan!("15-subplan-estimated.json"),
        plan!("15-union-analyzed.json"),
        plan!("15-union-estimated.json"),
        plan!("15-update-estimated.json"),
        plan!("15-window-analyzed.json"),
        plan!("15-window-estimated.json"),
        plan!("19-aggregate-analyzed.json"),
        plan!("19-aggregate-estimated.json"),
        plan!("19-bitmap-analyzed.json"),
        plan!("19-bitmap-estimated.json"),
        plan!("19-cte-analyzed.json"),
        plan!("19-cte-estimated.json"),
        plan!("19-indexonly-analyzed.json"),
        plan!("19-indexonly-estimated.json"),
        plan!("19-indexscan-analyzed.json"),
        plan!("19-indexscan-estimated.json"),
        plan!("19-initplan-analyzed.json"),
        plan!("19-initplan-estimated.json"),
        plan!("19-join3-analyzed.json"),
        plan!("19-join3-estimated.json"),
        plan!("19-merge-analyzed.json"),
        plan!("19-merge-estimated.json"),
        plan!("19-nestloop-analyzed.json"),
        plan!("19-nestloop-estimated.json"),
        plan!("19-neverran-analyzed.json"),
        plan!("19-parallel-analyzed.json"),
        plan!("19-parallel-estimated.json"),
        plan!("19-partitioned-analyzed.json"),
        plan!("19-partitioned-estimated.json"),
        plan!("19-sortlimit-analyzed.json"),
        plan!("19-sortlimit-estimated.json"),
        plan!("19-subplan-analyzed.json"),
        plan!("19-subplan-estimated.json"),
        plan!("19-union-analyzed.json"),
        plan!("19-union-estimated.json"),
        plan!("19-update-estimated.json"),
        plan!("19-window-analyzed.json"),
        plan!("19-window-estimated.json"),
    ];

    /// Each captured plan, and the tree drawn from it.
    const TREES: &[(&str, bool, &str)] = &[
        (
            "15-aggregate-analyzed.json",
            true,
            r#"HashAggregate  (6.77 ms · 2000 rows · Filter: (count(*) > 9) · Group Key: customer_id)  ◀ most work
└─ Seq Scan on orders  (1.33 ms · 20000 rows)

Execution time: 7.04 ms"#,
        ),
        (
            "15-aggregate-estimated.json",
            false,
            r#"HashAggregate  (cost 508.0 · ~667 rows · Filter: (count(*) > 9) · Group Key: customer_id)
└─ Seq Scan on orders  (cost 328.0 · ~20000 rows)  ◀ most work"#,
        ),
        (
            "15-bitmap-analyzed.json",
            true,
            r#"Bitmap Heap Scan on orders  (0.13 ms · 40 rows)  ◀ most work
└─ Bitmap Index Scan using orders_customer  (0.01 ms · 40 rows · Index Cond: (customer_id = ANY ('{5,6,7,8}'::integer[])))

Execution time: 0.18 ms"#,
        ),
        (
            "15-bitmap-estimated.json",
            false,
            r#"Bitmap Heap Scan on orders  (cost 103.2 · ~40 rows)  ◀ most work
└─ Bitmap Index Scan using orders_customer  (cost 17.4 · ~40 rows · Index Cond: (customer_id = ANY ('{5,6,7,8}'::integer[])))"#,
        ),
        (
            "15-cte-analyzed.json",
            true,
            r#"Inner Hash Join  (3.54 ms · 0 rows · Hash Cond: (b.customer_id = c.id))
├─ CTE big: HashAggregate  (3.31 ms · 2000 rows · Group Key: orders.customer_id)  ◀ most work
│  └─ Seq Scan on orders  (0.73 ms · 20000 rows)
├─ CTE Scan on big b  (3.54 ms · 0 rows · Filter: (spent > '600'::numeric))
└─ Hash  (never executed)
   └─ Seq Scan on customers c  (never executed)

Execution time: 3.67 ms"#,
        ),
        (
            "15-cte-estimated.json",
            false,
            r#"Inner Hash Join  (cost 557.8 · ~667 rows · Hash Cond: (b.customer_id = c.id))
├─ CTE big: HashAggregate  (cost 453.0 · ~2000 rows · Group Key: orders.customer_id)
│  └─ Seq Scan on orders  (cost 328.0 · ~20000 rows)  ◀ most work
├─ CTE Scan on big b  (cost 45.0 · ~667 rows · Filter: (spent > '600'::numeric))
└─ Hash  (cost 33.0 · ~2000 rows)
   └─ Seq Scan on customers c  (cost 33.0 · ~2000 rows)"#,
        ),
        (
            "15-indexonly-analyzed.json",
            true,
            r#"Index Only Scan using orders_pkey on orders  (0.01 ms · 49 rows · Index Cond: (id < 50))  ◀ most work

Execution time: 0.03 ms"#,
        ),
        (
            "15-indexonly-estimated.json",
            false,
            r#"Index Only Scan using orders_pkey on orders  (cost 5.1 · ~49 rows · Index Cond: (id < 50))  ◀ most work"#,
        ),
        (
            "15-indexscan-analyzed.json",
            true,
            r#"Index Scan using orders_pkey on orders  (0.01 ms · 11 rows · Index Cond: ((id >= 100) AND (id <= 110)))  ◀ most work

Execution time: 0.06 ms"#,
        ),
        (
            "15-indexscan-estimated.json",
            false,
            r#"Index Scan using orders_pkey on orders  (cost 8.5 · ~11 rows · Index Cond: ((id >= 100) AND (id <= 110)))  ◀ most work"#,
        ),
        (
            "15-initplan-analyzed.json",
            true,
            r#"Seq Scan on orders  (2.80 ms · 824 rows · Filter: (total > $0))
└─ InitPlan 1 (returns $0): Aggregate  (1.86 ms · 1 rows)  ◀ most work
   └─ Seq Scan on orders orders_1  (0.76 ms · 20000 rows)

Execution time: 2.83 ms"#,
        ),
        (
            "15-initplan-estimated.json",
            false,
            r#"Seq Scan on orders  (cost 756.0 · ~6667 rows · Filter: (total > $0))  ◀ most work
└─ InitPlan 1 (returns $0): Aggregate  (cost 378.0 · ~1 rows)
   └─ Seq Scan on orders orders_1  (cost 328.0 · ~20000 rows)"#,
        ),
        (
            "15-join3-analyzed.json",
            true,
            r#"Inner Hash Join  (18.10 ms · 12000 rows · Hash Cond: (l.order_id = o.id))  ◀ most work
├─ Seq Scan on order_lines l  (3.96 ms · 60000 rows)
└─ Hash  (5.70 ms · 4000 rows)
   └─ Inner Hash Join  (4.81 ms · 4000 rows · Hash Cond: (o.customer_id = c.id))
      ├─ Seq Scan on orders o  (1.69 ms · 20000 rows)
      └─ Hash  (0.24 ms · 400 rows)
         └─ Bitmap Heap Scan on customers c  (0.17 ms · 400 rows)
            └─ Bitmap Index Scan using customers_city  (0.04 ms · 400 rows · Index Cond: (city = 'north'::text))

Execution time: 18.59 ms"#,
        ),
        (
            "15-join3-estimated.json",
            false,
            r#"Inner Hash Join  (cost 1730.9 · ~12000 rows · Hash Cond: (l.order_id = o.id))
├─ Seq Scan on order_lines l  (cost 925.0 · ~60000 rows)  ◀ most work
└─ Hash  (cost 411.0 · ~4000 rows)
   └─ Inner Hash Join  (cost 411.0 · ~4000 rows · Hash Cond: (o.customer_id = c.id))
      ├─ Seq Scan on orders o  (cost 328.0 · ~20000 rows)
      └─ Hash  (cost 25.4 · ~400 rows)
         └─ Bitmap Heap Scan on customers c  (cost 25.4 · ~400 rows)
            └─ Bitmap Index Scan using customers_city  (cost 7.3 · ~400 rows · Index Cond: (city = 'north'::text))"#,
        ),
        (
            "15-merge-analyzed.json",
            true,
            r#"Inner Merge Join  (16.38 ms · 4326 rows · Merge Cond: (l.order_id = o.id))
├─ Index Scan using order_lines_pkey on order_lines l  (11.37 ms · 59944 rows)  ◀ most work
└─ Sort  (2.34 ms · 1442 rows · Sort Key: o.id)
   └─ Seq Scan on orders o  (2.12 ms · 1442 rows · Filter: (total > '90'::numeric))

Execution time: 16.53 ms"#,
        ),
        (
            "15-merge-estimated.json",
            false,
            r#"Inner Merge Join  (cost 3678.6 · ~4326 rows · Merge Cond: (l.order_id = o.id))
├─ Index Scan using order_lines_pkey on order_lines l  (cost 3024.6 · ~60000 rows)  ◀ most work
└─ Sort  (cost 457.3 · ~1442 rows · Sort Key: o.id)
   └─ Seq Scan on orders o  (cost 378.0 · ~1442 rows · Filter: (total > '90'::numeric))"#,
        ),
        (
            "15-nestloop-analyzed.json",
            true,
            r#"Nested Loop  (0.18 ms · 30 rows)
├─ Index Scan using customers_pkey on customers c  (0.01 ms · 3 rows · Index Cond: (id < 4))
└─ Bitmap Heap Scan on orders o  (0.16 ms · 10 rows · 3 loops)  ◀ most work
   └─ Bitmap Index Scan using orders_customer  (0.03 ms · 10 rows · 3 loops · Index Cond: (customer_id = c.id))

Execution time: 0.28 ms"#,
        ),
        (
            "15-nestloop-estimated.json",
            false,
            r#"Nested Loop  (cost 108.6 · ~30 rows)
├─ Index Scan using customers_pkey on customers c  (cost 8.3 · ~3 rows · Index Cond: (id < 4))
└─ Bitmap Heap Scan on orders o  (cost 33.3 · ~10 rows · ~3 loops)  ◀ most work
   └─ Bitmap Index Scan using orders_customer  (cost 4.4 · ~10 rows · ~3 loops · Index Cond: (customer_id = c.id))"#,
        ),
        (
            "15-neverran-analyzed.json",
            true,
            r#"Nested Loop  (0.01 ms · 0 rows)
├─ Index Scan using customers_pkey on customers c  (0.01 ms · 0 rows · Index Cond: (id = '-1'::integer))  ◀ most work
└─ Bitmap Heap Scan on orders o  (never executed)
   └─ Bitmap Index Scan using orders_customer  (never executed · Index Cond: (customer_id = '-1'::integer))

Execution time: 0.09 ms"#,
        ),
        (
            "15-parallel-analyzed.json",
            true,
            r#"Finalize Aggregate  (6.72 ms · 1 rows)
└─ Gather  (6.72 ms · 3 rows · 2 workers)  ◀ most work
   └─ Partial Aggregate  (1.89 ms · 1 rows · 3 loops)
      └─ Parallel Seq Scan on order_lines  (1.68 ms · 4000 rows · 3 loops · Filter: (qty = 3))

Execution time: 6.79 ms"#,
        ),
        (
            "15-parallel-estimated.json",
            false,
            r#"Finalize Aggregate  (cost 650.0 · ~1 rows)
└─ Gather  (cost 650.0 · ~2 rows · 2 workers)
   └─ Partial Aggregate  (cost 650.0 · ~1 rows)
      └─ Parallel Seq Scan on order_lines  (cost 637.5 · ~5012 rows · Filter: (qty = 3))  ◀ most work"#,
        ),
        (
            "15-partitioned-analyzed.json",
            true,
            r#"HashAggregate  (7.30 ms · 3 rows · Group Key: events.kind)  ◀ most work
└─ Append  (4.59 ms · 16929 rows)
   ├─ Seq Scan on events_2025 events_1  (1.66 ms · 2623 rows · Filter: (at >= '2025-11-01'::date))
   └─ Seq Scan on events_2026 events_2  (1.83 ms · 14306 rows · Filter: (at >= '2025-11-01'::date))

Execution time: 7.39 ms"#,
        ),
        (
            "15-partitioned-estimated.json",
            false,
            r#"HashAggregate  (cost 707.7 · ~3 rows · Group Key: events.kind)
└─ Append  (cost 622.9 · ~16969 rows)
   ├─ Seq Scan on events_2025 events_1  (cost 281.2 · ~2664 rows · Filter: (at >= '2025-11-01'::date))  ◀ most work
   └─ Seq Scan on events_2026 events_2  (cost 256.8 · ~14305 rows · Filter: (at >= '2025-11-01'::date))"#,
        ),
        (
            "15-sortlimit-analyzed.json",
            true,
            r#"Limit  (4.58 ms · 5 rows)
└─ Sort  (4.58 ms · 5 rows · Sort Key: total DESC, id)  ◀ most work
   └─ Seq Scan on orders  (2.10 ms · 20000 rows)

Execution time: 4.61 ms"#,
        ),
        (
            "15-sortlimit-estimated.json",
            false,
            r#"Limit  (cost 660.2 · ~5 rows)
└─ Sort  (cost 710.2 · ~20000 rows · Sort Key: total DESC, id)  ◀ most work
   └─ Seq Scan on orders  (cost 328.0 · ~20000 rows)"#,
        ),
        (
            "15-subplan-analyzed.json",
            true,
            r#"Index Scan using customers_pkey on customers c  (0.03 ms · 5 rows · Index Cond: (id < 6))
└─ SubPlan 1: Aggregate  (0.02 ms · 1 rows · 5 loops)
   └─ Index Only Scan using orders_customer on orders o  (0.01 ms · 10 rows · 5 loops · Index Cond: (customer_id = c.id))  ◀ most work

Execution time: 0.06 ms"#,
        ),
        (
            "15-subplan-estimated.json",
            false,
            r#"Index Scan using customers_pkey on customers c  (cost 30.9 · ~5 rows · Index Cond: (id < 6))
└─ SubPlan 1: Aggregate  (cost 4.5 · ~1 rows · ~5 loops)
   └─ Index Only Scan using orders_customer on orders o  (cost 4.5 · ~10 rows · ~5 loops · Index Cond: (customer_id = c.id))  ◀ most work"#,
        ),
        (
            "15-union-analyzed.json",
            true,
            r#"Append  (1.03 ms · 606 rows)
├─ Bitmap Heap Scan on customers  (0.07 ms · 400 rows)
│  └─ Bitmap Index Scan using customers_city  (0.02 ms · 400 rows · Index Cond: (city = 'north'::text))
└─ Seq Scan on orders  (0.94 ms · 206 rows · Filter: (total > '96'::numeric))  ◀ most work

Execution time: 1.06 ms"#,
        ),
        (
            "15-union-estimated.json",
            false,
            r#"Append  (cost 412.5 · ~606 rows)
├─ Bitmap Heap Scan on customers  (cost 25.4 · ~400 rows)
│  └─ Bitmap Index Scan using customers_city  (cost 7.3 · ~400 rows · Index Cond: (city = 'north'::text))
└─ Seq Scan on orders  (cost 378.0 · ~206 rows · Filter: (total > '96'::numeric))  ◀ most work"#,
        ),
        (
            "15-update-estimated.json",
            false,
            r#"Update on orders  (cost 8.3 · ~1 rows)
└─ Index Scan using orders_pkey on orders  (cost 8.3 · ~1 rows · Index Cond: (id = 7))  ◀ most work"#,
        ),
        (
            "15-window-analyzed.json",
            true,
            r#"WindowAgg  (0.49 ms · 190 rows)
└─ Sort  (0.39 ms · 190 rows · Sort Key: customer_id, total DESC)
   └─ Bitmap Heap Scan on orders  (0.24 ms · 190 rows)  ◀ most work
      └─ Bitmap Index Scan using orders_customer  (0.01 ms · 190 rows · Index Cond: (customer_id < 20))

Execution time: 0.59 ms"#,
        ),
        (
            "15-window-estimated.json",
            false,
            r#"WindowAgg  (cost 153.4 · ~219 rows)
└─ Sort  (cost 149.6 · ~219 rows · Sort Key: customer_id, total DESC)
   └─ Bitmap Heap Scan on orders  (cost 140.5 · ~219 rows)  ◀ most work
      └─ Bitmap Index Scan using orders_customer  (cost 5.9 · ~219 rows · Index Cond: (customer_id < 20))"#,
        ),
        (
            "19-aggregate-analyzed.json",
            true,
            r#"HashAggregate  (6.79 ms · 2000 rows · Filter: (count(*) > 9) · Group Key: customer_id)  ◀ most work
└─ Seq Scan on orders  (1.34 ms · 20000 rows)

Execution time: 7.09 ms"#,
        ),
        (
            "19-aggregate-estimated.json",
            false,
            r#"HashAggregate  (cost 508.0 · ~667 rows · Filter: (count(*) > 9) · Group Key: customer_id)
└─ Seq Scan on orders  (cost 328.0 · ~20000 rows)  ◀ most work"#,
        ),
        (
            "19-bitmap-analyzed.json",
            true,
            r#"Bitmap Heap Scan on orders  (0.16 ms · 40 rows)  ◀ most work
└─ Bitmap Index Scan using orders_customer  (0.03 ms · 40 rows · Index Cond: (customer_id = ANY ('{5,6,7,8}'::integer[])))

Execution time: 0.21 ms"#,
        ),
        (
            "19-bitmap-estimated.json",
            false,
            r#"Bitmap Heap Scan on orders  (cost 103.2 · ~40 rows)  ◀ most work
└─ Bitmap Index Scan using orders_customer  (cost 17.4 · ~40 rows · Index Cond: (customer_id = ANY ('{5,6,7,8}'::integer[])))"#,
        ),
        (
            "19-cte-analyzed.json",
            true,
            r#"Inner Hash Join  (6.77 ms · 0 rows · Hash Cond: (c.id = b.customer_id))
├─ CTE big: HashAggregate  (6.29 ms · 2000 rows · Group Key: orders.customer_id)  ◀ most work
│  └─ Seq Scan on orders  (1.27 ms · 20000 rows)
├─ Seq Scan on customers c  (0.01 ms · 1 rows)
└─ Hash  (6.75 ms · 0 rows)
   └─ CTE Scan on big b  (6.75 ms · 0 rows · Filter: (spent > '600'::numeric))

Execution time: 6.92 ms"#,
        ),
        (
            "19-cte-estimated.json",
            false,
            r#"Inner Hash Join  (cost 553.5 · ~667 rows · Hash Cond: (c.id = b.customer_id))
├─ CTE big: HashAggregate  (cost 453.0 · ~2000 rows · Group Key: orders.customer_id)
│  └─ Seq Scan on orders  (cost 328.0 · ~20000 rows)  ◀ most work
├─ Seq Scan on customers c  (cost 33.0 · ~2000 rows)
└─ Hash  (cost 45.0 · ~667 rows)
   └─ CTE Scan on big b  (cost 45.0 · ~667 rows · Filter: (spent > '600'::numeric))"#,
        ),
        (
            "19-indexonly-analyzed.json",
            true,
            r#"Index Only Scan using orders_pkey on orders  (0.02 ms · 49 rows · Index Cond: (id < 50))  ◀ most work

Execution time: 0.05 ms"#,
        ),
        (
            "19-indexonly-estimated.json",
            false,
            r#"Index Only Scan using orders_pkey on orders  (cost 5.1 · ~49 rows · Index Cond: (id < 50))  ◀ most work"#,
        ),
        (
            "19-indexscan-analyzed.json",
            true,
            r#"Index Scan using orders_pkey on orders  (0.02 ms · 11 rows · Index Cond: ((id >= 100) AND (id <= 110)))  ◀ most work

Execution time: 0.08 ms"#,
        ),
        (
            "19-indexscan-estimated.json",
            false,
            r#"Index Scan using orders_pkey on orders  (cost 8.5 · ~11 rows · Index Cond: ((id >= 100) AND (id <= 110)))  ◀ most work"#,
        ),
        (
            "19-initplan-analyzed.json",
            true,
            r#"Seq Scan on orders  (5.36 ms · 824 rows · Filter: (total > (InitPlan expr_1).col1))
└─ InitPlan expr_1: Aggregate  (3.57 ms · 1 rows)  ◀ most work
   └─ Seq Scan on orders orders_1  (1.29 ms · 20000 rows)

Execution time: 5.47 ms"#,
        ),
        (
            "19-initplan-estimated.json",
            false,
            r#"Seq Scan on orders  (cost 756.0 · ~6667 rows · Filter: (total > (InitPlan expr_1).col1))  ◀ most work
└─ InitPlan expr_1: Aggregate  (cost 378.0 · ~1 rows)
   └─ Seq Scan on orders orders_1  (cost 328.0 · ~20000 rows)"#,
        ),
        (
            "19-join3-analyzed.json",
            true,
            r#"Inner Hash Join  (13.60 ms · 12000 rows · Hash Cond: (l.order_id = o.id))  ◀ most work
├─ Seq Scan on order_lines l  (3.37 ms · 60000 rows)
└─ Hash  (4.95 ms · 4000 rows)
   └─ Inner Hash Join  (4.25 ms · 4000 rows · Hash Cond: (o.customer_id = c.id))
      ├─ Seq Scan on orders o  (1.73 ms · 20000 rows)
      └─ Hash  (0.29 ms · 400 rows)
         └─ Bitmap Heap Scan on customers c  (0.20 ms · 400 rows)
            └─ Bitmap Index Scan using customers_city  (0.06 ms · 400 rows · Index Cond: (city = 'north'::text))

Execution time: 14.04 ms"#,
        ),
        (
            "19-join3-estimated.json",
            false,
            r#"Inner Hash Join  (cost 1730.5 · ~12000 rows · Hash Cond: (l.order_id = o.id))
├─ Seq Scan on order_lines l  (cost 925.0 · ~60000 rows)  ◀ most work
└─ Hash  (cost 411.0 · ~4000 rows)
   └─ Inner Hash Join  (cost 411.0 · ~4000 rows · Hash Cond: (o.customer_id = c.id))
      ├─ Seq Scan on orders o  (cost 328.0 · ~20000 rows)
      └─ Hash  (cost 25.4 · ~400 rows)
         └─ Bitmap Heap Scan on customers c  (cost 25.4 · ~400 rows)
            └─ Bitmap Index Scan using customers_city  (cost 7.3 · ~400 rows · Index Cond: (city = 'north'::text))"#,
        ),
        (
            "19-merge-analyzed.json",
            true,
            r#"Inner Merge Join  (15.13 ms · 4326 rows · Merge Cond: (l.order_id = o.id))
├─ Index Scan using order_lines_pkey on order_lines l  (10.41 ms · 59944 rows)  ◀ most work
└─ Sort  (1.89 ms · 1442 rows · Sort Key: o.id)
   └─ Seq Scan on orders o  (1.69 ms · 1442 rows · Filter: (total > '90'::numeric))

Execution time: 15.29 ms"#,
        ),
        (
            "19-merge-estimated.json",
            false,
            r#"Inner Merge Join  (cost 3673.7 · ~4326 rows · Merge Cond: (l.order_id = o.id))
├─ Index Scan using order_lines_pkey on order_lines l  (cost 3019.8 · ~60000 rows)  ◀ most work
└─ Sort  (cost 457.3 · ~1442 rows · Sort Key: o.id)
   └─ Seq Scan on orders o  (cost 378.0 · ~1442 rows · Filter: (total > '90'::numeric))"#,
        ),
        (
            "19-nestloop-analyzed.json",
            true,
            r#"Nested Loop  (0.17 ms · 30 rows)
├─ Index Scan using customers_pkey on customers c  (0.01 ms · 3 rows · Index Cond: (id < 4))
└─ Bitmap Heap Scan on orders o  (0.15 ms · 10 rows · 3 loops)  ◀ most work
   └─ Bitmap Index Scan using orders_customer  (0.02 ms · 10 rows · 3 loops · Index Cond: (customer_id = c.id))

Execution time: 0.27 ms"#,
        ),
        (
            "19-nestloop-estimated.json",
            false,
            r#"Nested Loop  (cost 108.6 · ~30 rows)
├─ Index Scan using customers_pkey on customers c  (cost 8.3 · ~3 rows · Index Cond: (id < 4))
└─ Bitmap Heap Scan on orders o  (cost 33.3 · ~10 rows · ~3 loops)  ◀ most work
   └─ Bitmap Index Scan using orders_customer  (cost 4.4 · ~10 rows · ~3 loops · Index Cond: (customer_id = c.id))"#,
        ),
        (
            "19-neverran-analyzed.json",
            true,
            r#"Nested Loop  (0.01 ms · 0 rows)
├─ Index Scan using customers_pkey on customers c  (0.01 ms · 0 rows · Index Cond: (id = '-1'::integer))  ◀ most work
└─ Bitmap Heap Scan on orders o  (never executed)
   └─ Bitmap Index Scan using orders_customer  (never executed · Index Cond: (customer_id = '-1'::integer))

Execution time: 0.10 ms"#,
        ),
        (
            "19-parallel-analyzed.json",
            true,
            r#"Finalize Aggregate  (6.98 ms · 1 rows)
└─ Gather  (6.97 ms · 3 rows · 2 workers)  ◀ most work
   └─ Partial Aggregate  (1.44 ms · 1 rows · 3 loops)
      └─ Parallel Seq Scan on order_lines  (1.23 ms · 4000 rows · 3 loops · Filter: (qty = 3))

Execution time: 7.08 ms"#,
        ),
        (
            "19-parallel-estimated.json",
            false,
            r#"Finalize Aggregate  (cost 650.1 · ~1 rows)
└─ Gather  (cost 650.1 · ~2 rows · 2 workers)
   └─ Partial Aggregate  (cost 650.1 · ~1 rows)
      └─ Parallel Seq Scan on order_lines  (cost 637.5 · ~5028 rows · Filter: (qty = 3))  ◀ most work"#,
        ),
        (
            "19-partitioned-analyzed.json",
            true,
            r#"HashAggregate  (6.68 ms · 3 rows · Group Key: events.kind)  ◀ most work
└─ Append  (3.85 ms · 16929 rows)
   ├─ Seq Scan on events_2025 events_1  (1.15 ms · 2623 rows · Filter: (at >= '2025-11-01'::date))
   └─ Seq Scan on events_2026 events_2  (1.53 ms · 14306 rows · Filter: (at >= '2025-11-01'::date))

Execution time: 6.78 ms"#,
        ),
        (
            "19-partitioned-estimated.json",
            false,
            r#"HashAggregate  (cost 707.7 · ~3 rows · Group Key: events.kind)
└─ Append  (cost 622.9 · ~16969 rows)
   ├─ Seq Scan on events_2025 events_1  (cost 281.2 · ~2664 rows · Filter: (at >= '2025-11-01'::date))  ◀ most work
   └─ Seq Scan on events_2026 events_2  (cost 256.8 · ~14305 rows · Filter: (at >= '2025-11-01'::date))"#,
        ),
        (
            "19-sortlimit-analyzed.json",
            true,
            r#"Limit  (4.32 ms · 5 rows)
└─ Sort  (4.32 ms · 5 rows · Sort Key: total DESC, id)  ◀ most work
   └─ Seq Scan on orders  (1.80 ms · 20000 rows)

Execution time: 4.35 ms"#,
        ),
        (
            "19-sortlimit-estimated.json",
            false,
            r#"Limit  (cost 660.2 · ~5 rows)
└─ Sort  (cost 710.2 · ~20000 rows · Sort Key: total DESC, id)  ◀ most work
   └─ Seq Scan on orders  (cost 328.0 · ~20000 rows)"#,
        ),
        (
            "19-subplan-analyzed.json",
            true,
            r#"Index Scan using customers_pkey on customers c  (0.06 ms · 5 rows · Index Cond: (id < 6))
└─ SubPlan expr_1: Aggregate  (0.04 ms · 1 rows · 5 loops)
   └─ Index Only Scan using orders_customer on orders o  (0.04 ms · 10 rows · 5 loops · Index Cond: (customer_id = c.id))  ◀ most work

Execution time: 0.15 ms"#,
        ),
        (
            "19-subplan-estimated.json",
            false,
            r#"Index Scan using customers_pkey on customers c  (cost 30.9 · ~5 rows · Index Cond: (id < 6))
└─ SubPlan expr_1: Aggregate  (cost 4.5 · ~1 rows · ~5 loops)
   └─ Index Only Scan using orders_customer on orders o  (cost 4.5 · ~10 rows · ~5 loops · Index Cond: (customer_id = c.id))  ◀ most work"#,
        ),
        (
            "19-union-analyzed.json",
            true,
            r#"Append  (1.90 ms · 606 rows)
├─ Bitmap Heap Scan on customers  (0.13 ms · 400 rows)
│  └─ Bitmap Index Scan using customers_city  (0.03 ms · 400 rows · Index Cond: (city = 'north'::text))
└─ Seq Scan on orders  (1.72 ms · 206 rows · Filter: (total > '96'::numeric))  ◀ most work

Execution time: 1.97 ms"#,
        ),
        (
            "19-union-estimated.json",
            false,
            r#"Append  (cost 406.4 · ~606 rows)
├─ Bitmap Heap Scan on customers  (cost 25.4 · ~400 rows)
│  └─ Bitmap Index Scan using customers_city  (cost 7.3 · ~400 rows · Index Cond: (city = 'north'::text))
└─ Seq Scan on orders  (cost 378.0 · ~206 rows · Filter: (total > '96'::numeric))  ◀ most work"#,
        ),
        (
            "19-update-estimated.json",
            false,
            r#"Update on orders  (cost 8.3 · ~1 rows)
└─ Index Scan using orders_pkey on orders  (cost 8.3 · ~1 rows · Index Cond: (id = 7))  ◀ most work"#,
        ),
        (
            "19-window-analyzed.json",
            true,
            r#"WindowAgg  (0.40 ms · 190 rows)
└─ Sort  (0.31 ms · 190 rows · Sort Key: customer_id, total DESC)
   └─ Bitmap Heap Scan on orders  (0.21 ms · 190 rows)  ◀ most work
      └─ Bitmap Index Scan using orders_customer  (0.01 ms · 190 rows · Index Cond: (customer_id < 20))

Execution time: 0.50 ms"#,
        ),
        (
            "19-window-estimated.json",
            false,
            r#"WindowAgg  (cost 153.4 · ~219 rows)
└─ Sort  (cost 149.6 · ~219 rows · Sort Key: customer_id, total DESC)
   └─ Bitmap Heap Scan on orders  (cost 140.5 · ~219 rows)  ◀ most work
      └─ Bitmap Index Scan using orders_customer  (cost 5.9 · ~219 rows · Index Cond: (customer_id < 20))"#,
        ),
    ];

    fn tree(json: &str, analyze: bool) -> String {
        plan_text(Dialect::Postgres, &[vec![Value::text(json)]], analyze).expect("a plan")
    }

    #[test]
    fn captured_plans_become_trees() {
        assert_eq!(TREES.len(), PLANS.len());
        for (name, analyze, expected) in TREES {
            let (_, json) = PLANS
                .iter()
                .find(|(n, _)| n == name)
                .expect("a captured plan of that name");
            assert_eq!(tree(json, *analyze), *expected, "{name}");
        }
    }
}

/// SQL Server showplans: `<version>-<statement>-<estimated|actual>.xml` in
/// `sqlserver_plans/`, as the adapter returns them (`SET SHOWPLAN_XML ON`,
/// `SET STATISTICS XML ON`) from SQL Server 2022 (16.0, CU28), on tables
/// made for them:
///
/// ```sql
/// CREATE TABLE customers (id INT PRIMARY KEY, name VARCHAR(40), city VARCHAR(20));
/// CREATE INDEX customers_city ON customers (city);
/// CREATE TABLE orders (id INT PRIMARY KEY, customer_id INT NOT NULL REFERENCES customers(id),
///   total DECIMAL(10,2));
/// CREATE INDEX orders_customer ON orders (customer_id);
/// -- 2000 customers in 5 cities, 200000 orders; UPDATE STATISTICS … WITH FULLSCAN.
/// ```
///
/// - join: `SELECT c.name, o.total FROM customers c JOIN orders o ON o.customer_id = c.id
///   WHERE c.city = 'north'`
/// - sort: `SELECT TOP 5 id, total FROM orders ORDER BY total DESC` (parallel on its own)
/// - seek: `SELECT id, total FROM orders WHERE id BETWEEN 100 AND 110`
/// - scan: `SELECT id FROM orders WHERE total > 96`
/// - parallel: `SELECT customer_id, COUNT(*) AS n FROM orders GROUP BY customer_id
///   OPTION (USE HINT('ENABLE_PARALLEL_PLAN_PREFERENCE'))` (batch mode on rowstore)
mod sqlserver {
    use super::super::{showplan, tree_text};

    macro_rules! plan {
        ($name:literal) => {
            ($name, include_str!(concat!("sqlserver_plans/", $name)))
        };
    }

    const PLANS: &[(&str, &str)] = &[
        plan!("2022-join-actual.xml"),
        plan!("2022-join-estimated.xml"),
        plan!("2022-parallel-actual.xml"),
        plan!("2022-parallel-estimated.xml"),
        plan!("2022-scan-actual.xml"),
        plan!("2022-scan-estimated.xml"),
        plan!("2022-seek-actual.xml"),
        plan!("2022-seek-estimated.xml"),
        plan!("2022-sort-actual.xml"),
        plan!("2022-sort-estimated.xml"),
    ];

    /// Each captured plan, and the tree drawn from it.
    const TREES: &[(&str, bool, &str)] = &[
        (
            "2022-join-actual.xml",
            true,
            r#"Hash Match (Inner Join)  (40000 rows · 84 ms · cost 1.94 · ~40000 rows)
├─ Clustered Index Scan on [dbo].[customers] [c] using [PK__customer__3213E83F22FEEA39]  (400 rows · 3 ms · cost 0.0144 · ~400 rows · where [master].[dbo].[customers].[city] as [c].[city]='north')
└─ Clustered Index Scan on [dbo].[orders] [o] using [PK__orders__3213E83FF845D02D]  (200000 rows · 43 ms · cost 0.957 · ~200000 rows)  ◀ most work"#,
        ),
        (
            "2022-join-estimated.xml",
            false,
            r#"Hash Match (Inner Join)  (cost 1.94 · ~40000 rows)  ◀ most work
├─ Clustered Index Scan on [dbo].[customers] [c] using [PK__customer__3213E83F22FEEA39]  (cost 0.0144 · ~400 rows · where [master].[dbo].[customers].[city] as [c].[city]='north')
└─ Clustered Index Scan on [dbo].[orders] [o] using [PK__orders__3213E83FF845D02D]  (cost 0.957 · ~200000 rows)"#,
        ),
        (
            "2022-parallel-actual.xml",
            true,
            r#"Parallelism (Gather Streams)  (2000 rows · 885 ms · cost 0.601 · ~2000 rows)
└─ Compute Scalar  (2000 rows · 19 ms · cost 0.572 · ~2000 rows)
   └─ Hash Match (Aggregate)  (2000 rows · 440 ms · cost 0.572 · ~2000 rows)  ◀ most work
      └─ Index Scan on [dbo].[orders] using [orders_customer]  (200000 rows · 274 ms · cost 0.552 · ~200000 rows)"#,
        ),
        (
            "2022-parallel-estimated.xml",
            false,
            r#"Parallelism (Gather Streams)  (cost 0.601 · ~2000 rows)
└─ Compute Scalar  (cost 0.572 · ~2000 rows)
   └─ Hash Match (Aggregate)  (cost 0.572 · ~2000 rows)
      └─ Index Scan on [dbo].[orders] using [orders_customer]  (cost 0.552 · ~200000 rows)  ◀ most work"#,
        ),
        (
            "2022-scan-actual.xml",
            true,
            r#"Clustered Index Scan on [dbo].[orders] using [PK__orders__3213E83FF845D02D]  (2061 rows · 31 ms · cost 0.957 · ~2061 rows · where [master].[dbo].[orders].[total]>(96.00))  ◀ most work"#,
        ),
        (
            "2022-scan-estimated.xml",
            false,
            r#"Clustered Index Scan on [dbo].[orders] using [PK__orders__3213E83FF845D02D]  (cost 0.957 · ~2061 rows · where [master].[dbo].[orders].[total]>(96.00))  ◀ most work"#,
        ),
        (
            "2022-seek-actual.xml",
            true,
            r#"Clustered Index Seek on [dbo].[orders] using [PK__orders__3213E83FF845D02D]  (11 rows · 0 ms · cost 0.00329 · ~11 rows)  ◀ most work"#,
        ),
        (
            "2022-seek-estimated.xml",
            false,
            r#"Clustered Index Seek on [dbo].[orders] using [PK__orders__3213E83FF845D02D]  (cost 0.00329 · ~11 rows)  ◀ most work"#,
        ),
        (
            "2022-sort-actual.xml",
            true,
            r#"Top  (5 rows · 342 ms · cost 3.50 · ~5 rows)
└─ Parallelism (Gather Streams)  (5 rows · 342 ms · cost 3.50 · ~5 rows)  ◀ most work
   └─ Sort (TopN Sort)  (60 rows · 83 ms · cost 3.47 · ~5 rows)
      └─ Clustered Index Scan on [dbo].[orders] using [PK__orders__3213E83FF845D02D]  (200000 rows · 46 ms · cost 0.773 · ~200000 rows)"#,
        ),
        (
            "2022-sort-estimated.xml",
            false,
            r#"Top  (cost 3.50 · ~5 rows)
└─ Parallelism (Gather Streams)  (cost 3.50 · ~5 rows)
   └─ Sort (TopN Sort)  (cost 3.47 · ~5 rows)  ◀ most work
      └─ Clustered Index Scan on [dbo].[orders] using [PK__orders__3213E83FF845D02D]  (cost 0.773 · ~200000 rows)"#,
        ),
    ];

    #[test]
    fn captured_plans_become_trees() {
        assert_eq!(TREES.len(), PLANS.len());
        for (name, analyze, expected) in TREES {
            let (_, xml) = PLANS
                .iter()
                .find(|(n, _)| n == name)
                .expect("a captured plan of that name");
            let nodes = showplan::nodes(&[(*xml).to_owned()], *analyze).expect("a plan");
            assert_eq!(tree_text(&nodes), *expected, "{name}");
        }
    }
}

/// SQLite plans: `<version>-<statement>.txt` in `sqlite_plans/`, the rows
/// of `EXPLAIN QUERY PLAN` (`id|parent|notused|detail`) from SQLite 3.54.1
/// (the version the adapter bundles), on tables made for them:
///
/// ```sql
/// CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT, city TEXT);
/// CREATE INDEX customers_city ON customers (city);
/// CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers,
///   total REAL);
/// CREATE INDEX orders_customer ON orders (customer_id);
/// ```
///
/// - scan: `SELECT * FROM orders WHERE total > 90`
/// - search: `SELECT * FROM orders WHERE customer_id = 7`
/// - join: `SELECT c.name, o.total FROM customers c JOIN orders o ON o.customer_id = c.id
///   WHERE c.city = 'north'`
/// - subquery: `SELECT name FROM customers c WHERE (SELECT count(*) FROM orders o
///   WHERE o.customer_id = c.id) > 5`
/// - compound: `SELECT id FROM customers WHERE city = 'north' UNION SELECT customer_id
///   FROM orders WHERE total > 90`
/// - sort: `SELECT city, count(*) AS n FROM customers GROUP BY city ORDER BY n DESC`
mod sqlite {
    use super::*;

    macro_rules! plan {
        ($name:literal) => {
            ($name, include_str!(concat!("sqlite_plans/", $name)))
        };
    }

    const PLANS: &[(&str, &str)] = &[
        plan!("3.54-compound.txt"),
        plan!("3.54-join.txt"),
        plan!("3.54-scan.txt"),
        plan!("3.54-search.txt"),
        plan!("3.54-sort.txt"),
        plan!("3.54-subquery.txt"),
    ];

    /// Each captured plan, and the tree drawn from it. SQLite gives no
    /// figures: no step is marked. A join's tables are steps side by side,
    /// in the order they are read.
    const TREES: &[(&str, &str)] = &[
        (
            "3.54-compound.txt",
            "MERGE (UNION)
├─ LEFT
│  └─ SEARCH customers USING COVERING INDEX customers_city (city=?)
└─ RIGHT
   └─ SCAN orders USING INDEX orders_customer",
        ),
        (
            "3.54-join.txt",
            "├─ SEARCH c USING INDEX customers_city (city=?)
└─ SEARCH o USING INDEX orders_customer (customer_id=?)",
        ),
        ("3.54-scan.txt", "SCAN orders"),
        (
            "3.54-search.txt",
            "SEARCH orders USING INDEX orders_customer (customer_id=?)",
        ),
        (
            "3.54-sort.txt",
            "├─ SCAN customers USING COVERING INDEX customers_city
└─ USE TEMP B-TREE FOR ORDER BY",
        ),
        (
            "3.54-subquery.txt",
            "├─ SCAN c
└─ CORRELATED SCALAR SUBQUERY 1
   └─ SEARCH o USING COVERING INDEX orders_customer (customer_id=?)",
        ),
    ];

    /// The rows as the adapter returns them: integers, then the detail.
    fn rows(file: &str) -> Vec<Vec<Value>> {
        file.lines()
            .map(|line| {
                let mut parts = line.splitn(4, '|');
                let mut int = || {
                    Value::Int(
                        parts
                            .next()
                            .and_then(|p| p.parse().ok())
                            .expect("an integer"),
                    )
                };
                let (id, parent, unused) = (int(), int(), int());
                let detail = Value::text(parts.next().expect("the detail"));
                vec![id, parent, unused, detail]
            })
            .collect()
    }

    #[test]
    fn captured_plans_become_trees() {
        assert_eq!(TREES.len(), PLANS.len());
        for (name, expected) in TREES {
            let (_, file) = PLANS
                .iter()
                .find(|(n, _)| n == name)
                .expect("a captured plan of that name");
            let text = plan_text(Dialect::Sqlite, &rows(file), false).expect("a plan");
            assert_eq!(text, *expected, "{name}");
        }
    }
}

/// Plans that come as trees already and are shown as they came: MySQL's
/// `EXPLAIN FORMAT=TREE` and `EXPLAIN ANALYZE` (one row, the tree in its
/// one column), DuckDB's `EXPLAIN` and `EXPLAIN ANALYZE` (one row, the
/// plan in its last column) and ClickHouse's `EXPLAIN` (a row a line).
/// Taken from MySQL 8.4.13, DuckDB 2.0.0 (the version the adapter
/// bundles) and ClickHouse 25.8, the versions the tests run on, for
/// `SELECT c.city, COUNT(*) AS n, SUM(o.total) AS spent FROM customers c
/// JOIN orders o ON o.customer_id = c.id WHERE c.city <> 'west' GROUP BY
/// c.city ORDER BY spent DESC` (with `!=` and `count()` on ClickHouse) on
/// tables like the SQLite ones above, with 200 customers and 2000 orders.
mod as_they_come {
    use super::*;

    const MYSQL: &[(&str, bool, &str)] = &[
        (
            "8.4-joinsort-estimated.txt",
            false,
            include_str!("mysql_plans/8.4-joinsort-estimated.txt"),
        ),
        (
            "8.4-joinsort-analyzed.txt",
            true,
            include_str!("mysql_plans/8.4-joinsort-analyzed.txt"),
        ),
    ];

    const DUCKDB: &[(&str, bool, &str)] = &[
        (
            "2.0-joinsort-estimated.txt",
            false,
            include_str!("duckdb_plans/2.0-joinsort-estimated.txt"),
        ),
        (
            "2.0-joinsort-analyzed.txt",
            true,
            include_str!("duckdb_plans/2.0-joinsort-analyzed.txt"),
        ),
    ];

    const CLICKHOUSE: &str = include_str!("clickhouse_plans/25.8-joinsort-estimated.txt");

    #[test]
    fn mysql_trees_are_shown_as_they_came() {
        for (name, analyze, file) in MYSQL {
            let plan = file.trim_end();
            let text = plan_text(Dialect::MySql, &[vec![Value::text(plan)]], *analyze);
            assert_eq!(text.as_deref(), Ok(plan), "{name}");
            // The tree as MySQL draws it: an arrow a step, four spaces a
            // level, the sort above the join.
            let lines: Vec<&str> = plan.lines().collect();
            assert!(lines[0].starts_with("-> Sort: spent DESC"), "{name}");
            assert!(lines[3].starts_with("            -> Nested loop inner join"));
            assert_eq!(*analyze, plan.contains("(actual time="), "{name}");
        }
    }

    #[test]
    fn duckdb_plans_are_shown_as_they_came() {
        for (name, analyze, file) in DUCKDB {
            let plan = file.trim_end();
            let key = if *analyze {
                "analyzed_plan"
            } else {
                "physical_plan"
            };
            let rows = [vec![Value::text(key), Value::text(plan)]];
            assert_eq!(
                plan_text(Dialect::DuckDb, &rows, *analyze).as_deref(),
                Ok(plan),
                "{name}"
            );
            assert!(plan.contains("╭─ Hash Join"), "{name}");
            assert_eq!(*analyze, plan.contains("Total Time:"), "{name}");
        }
    }

    #[test]
    fn clickhouse_plans_are_shown_as_they_came() {
        let rows: Vec<Vec<Value>> = CLICKHOUSE.lines().map(|l| vec![Value::text(l)]).collect();
        let text = plan_text(Dialect::ClickHouse, &rows, false).expect("a plan");
        assert_eq!(text, CLICKHOUSE.trim_end());
        assert!(text.starts_with("Expression (Project names)\n  Sorting (Sorting for ORDER BY)"));
    }
}
