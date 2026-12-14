#!/bin/sh
# Builds a folder of data files for the files recording (docs/demo/files.tape):
# the fictional shop of make-demo-db.sh as CSV, Parquet and JSON Lines.
#
#   sh docs/demo/make-demo-files.sh /tmp/shop-data
#
# Uses `tablecli` from PATH, with its DuckDB plugin (Parquet is written by
# DuckDB), and the `sqlite3` CLI through make-demo-db.sh.
set -eu

dir="${1:?usage: make-demo-files.sh DIR}"
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Never the caller's own connections or history.
export TABLECLI_CONFIG_DIR="$work/config" TABLECLI_STATE_DIR="$work/state"

sh "$here/make-demo-db.sh" "$work/shop.db" >/dev/null
mkdir -p "$dir"
cd "$dir"
rm -f customers.csv products.jsonl orders.parquet order_items.parquet

tablecli "$work/shop.db" -e "select * from customers" --format csv > customers.csv
tablecli "$work/shop.db" -e "select id, sku, name, category, price, stock from products" \
    --format jsonl > products.jsonl
tablecli "$work/shop.db" -e "select id, customer_id, status, ordered_at, shipped_at from orders" \
    --format csv > "$work/orders.csv"
tablecli "$work/shop.db" -e "select * from order_items" --format csv > "$work/order_items.csv"
tablecli duckdb: -e "
copy (select * from read_csv('$work/orders.csv')) to 'orders.parquet' (format parquet);
copy (select * from read_csv('$work/order_items.csv')) to 'order_items.parquet' (format parquet);
" >/dev/null
echo "$dir"
