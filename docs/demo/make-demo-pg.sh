#!/bin/sh
# Start (or stop) a throwaway Postgres for the dashboard recording.
#
#   sh docs/demo/make-demo-pg.sh start   # a server on 127.0.0.1:54329, with work going on
#   sh docs/demo/make-demo-pg.sh stop    # remove it
#
# The server is a container named tablecli-demo-pg, reachable only from
# this machine, with no password (trust authentication): it holds nothing
# but made-up rows. `start` also puts work on it, so the dashboard has
# something to show: a steady load of small transactions, and one session
# holding a lock that another waits for.
set -eu

name=tablecli-demo-pg
port=54329

if ! command -v docker >/dev/null 2>&1; then
    echo "error: docker is required" >&2
    exit 1
fi

case "${1:-}" in
stop)
    docker rm -f "$name" >/dev/null 2>&1 || true
    exit 0
    ;;
start) ;;
*)
    echo "usage: $0 start|stop" >&2
    exit 2
    ;;
esac

docker rm -f "$name" >/dev/null 2>&1 || true
docker run -d --name "$name" \
    -e POSTGRES_USER=app -e POSTGRES_DB=shop -e POSTGRES_HOST_AUTH_METHOD=trust \
    -p "127.0.0.1:$port:5432" \
    postgres:17-alpine -c shared_preload_libraries=pg_stat_statements >/dev/null

# The image starts a temporary server first; wait for the real one, which
# is the one that listens on TCP.
tries=0
until docker exec "$name" pg_isready -q -h 127.0.0.1 -U app -d shop; do
    tries=$((tries + 1))
    if [ "$tries" -gt 120 ]; then
        echo "error: the server did not start" >&2
        exit 1
    fi
    sleep 0.5
done

docker exec -i "$name" psql -q -U app -d shop <<'SQL'
CREATE EXTENSION pg_stat_statements;
CREATE TABLE customers (id int PRIMARY KEY, name text NOT NULL, country text NOT NULL);
CREATE TABLE orders (id int PRIMARY KEY, customer_id int NOT NULL REFERENCES customers(id),
                     status text NOT NULL, total numeric(10,2) NOT NULL, ordered_at timestamptz NOT NULL);
CREATE TABLE order_items (order_id int NOT NULL REFERENCES orders(id), line int NOT NULL,
                          sku text NOT NULL, quantity int NOT NULL, PRIMARY KEY (order_id, line));
CREATE INDEX orders_customer ON orders(customer_id);
CREATE INDEX orders_status ON orders(status);
INSERT INTO customers SELECT g, 'Customer ' || g, (ARRAY['SE','PT','JP','CA','FR','DE'])[1 + g % 6]
  FROM generate_series(1, 5000) g;
INSERT INTO orders SELECT g, 1 + g % 5000, (ARRAY['pending','paid','shipped'])[1 + g % 3],
                          (g % 400) + 9.99, now() - (g || ' minutes')::interval
  FROM generate_series(1, 60000) g;
INSERT INTO order_items SELECT g, l, 'SKU-' || (g * l % 900), 1 + l FROM generate_series(1, 60000) g,
                               generate_series(1, 3) l;
DELETE FROM order_items WHERE order_id % 7 = 0;
ANALYZE;
SQL

# A steady load of small transactions.
docker exec -i "$name" sh -c 'cat > /tmp/load.sql' <<'SQL'
\set id random(1, 60000)
UPDATE orders SET total = total + 1 WHERE id = :id;
SELECT count(*) FROM order_items WHERE order_id = :id;
SELECT status, count(*) FROM orders WHERE customer_id = :id % 5000 + 1 GROUP BY status;
SQL
docker exec -d -e PGAPPNAME=storefront "$name" \
    pgbench -n -U app -f /tmp/load.sql -c 4 -R 120 -T 900 shop

# One session holds a lock, another waits for it.
docker exec -d -e PGAPPNAME=billing-job "$name" psql -q -U app -d shop \
    -c "BEGIN; UPDATE customers SET name = name WHERE id = 1; SELECT pg_sleep(900);"
sleep 1
docker exec -d -e PGAPPNAME=api "$name" psql -q -U app -d shop \
    -c "UPDATE customers SET country = 'SE' WHERE id = 1;"
echo "postgres://app@127.0.0.1:$port/shop?sslmode=disable"
