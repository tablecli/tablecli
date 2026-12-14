#!/bin/sh
# A throwaway MongoDB for the MongoDB recording (docs/demo/mongodb.tape): a
# small, entirely fictional shop of orders, customers and products.
#
#   sh docs/demo/make-demo-mongo.sh start    # prints the URL to connect to
#   sh docs/demo/make-demo-mongo.sh stop
#
# Needs Docker (pull `mongo:8` first, so the start is quick). The server
# listens on 127.0.0.1 only, without accounts: it holds nothing but this data.
set -eu

name=tablecli-demo-mongo
port=27029

case "${1:-}" in
stop)
    docker rm -f "$name" >/dev/null 2>&1 || true
    exit 0
    ;;
start) ;;
*)
    echo "usage: make-demo-mongo.sh start|stop" >&2
    exit 2
    ;;
esac

docker rm -f "$name" >/dev/null 2>&1 || true
docker run -d --name "$name" -p "127.0.0.1:$port:27017" mongo:8 >/dev/null
i=0
until docker exec "$name" mongosh --quiet --eval 'db.runCommand({ping: 1}).ok' >/dev/null 2>&1; do
    i=$((i + 1))
    [ "$i" -lt 60 ] || { echo "MongoDB did not start" >&2; exit 1; }
    sleep 0.5
done

docker exec -i "$name" mongosh --quiet shop >/dev/null <<'JS'
const first = ["Ada", "Bruno", "Clara", "Dmitri", "Elena", "Felix", "Greta", "Hugo", "Ines", "Jonas"];
const last = ["Moreau", "Okafor", "Tanaka", "Varga", "Lindqvist", "Castillo"];
const cities = [["Uppsala", "SE"], ["Porto", "PT"], ["Sapporo", "JP"], ["Halifax", "CA"], ["Lyon", "FR"], ["Leipzig", "DE"]];
const statuses = ["open", "paid", "shipped", "shipped", "shipped", "returned"];
const products = [
    ["KET-01", "Kettle", "kitchen", 39.0], ["MUG-04", "Stoneware mug", "kitchen", 12.5],
    ["LMP-02", "Desk lamp", "home", 54.0], ["RUG-07", "Wool rug", "home", 129.0],
    ["NTB-03", "Notebook", "stationery", 7.5], ["PEN-09", "Fountain pen", "stationery", 28.0],
    ["BAG-05", "Canvas bag", "accessories", 24.0], ["TEA-08", "Green tea", "pantry", 9.0],
];
db.products.insertMany(products.map(([sku, name, category, price], i) => (
    {_id: sku, name, category, price, stock: 20 + (i * 37) % 160})));
const customers = [];
for (let i = 1; i <= 60; i++) {
    const [city, country] = cities[i % cities.length];
    customers.push({_id: i, name: first[i % first.length] + " " + last[(i * 7) % last.length],
        email: "customer" + i + "@example.com", address: {city, country},
        newsletter: i % 3 === 0, signed_up: new Date(Date.UTC(2023, i % 12, 1 + (i % 27)))});
}
db.customers.insertMany(customers);
const orders = [];
for (let i = 1; i <= 240; i++) {
    const c = customers[(i * 17) % customers.length];
    const items = [];
    for (let l = 0; l <= i % 3; l++) {
        const [sku, name, , price] = products[(i + l * 3) % products.length];
        items.push({sku, name, quantity: 1 + (i + l) % 3, price});
    }
    const order = {_id: i, status: statuses[i % statuses.length],
        customer: {id: c._id, name: c.name, city: c.address.city, country: c.address.country},
        items, total: Math.round(items.reduce((t, x) => t + x.quantity * x.price, 0) * 100) / 100,
        created: new Date(Date.UTC(2024, 0, 1) + i * 36 * 3600 * 1000)};
    if (i % 5 === 0) order.tags = ["gift"];
    if (i % 11 === 0) order.coupon = "WELCOME";
    orders.push(order);
}
db.orders.insertMany(orders);
db.orders.createIndex({status: 1});
db.orders.createIndex({"customer.id": 1});
JS
echo "mongodb://127.0.0.1:$port/shop"
