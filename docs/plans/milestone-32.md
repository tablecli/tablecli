# Milestone 32 — keys across schemas

Goal: following a foreign key (`o`), listing the rows that reference a
row (`O`) and the diagram are right, and tested, where it is easiest to
get them wrong: keys of several columns, and tables of the same name in
different schemas or databases.

A reader asked for exactly this coverage. Tried on real servers before
anything was changed (Postgres 19, MySQL 8.4, MariaDB 11.4, DuckDB 1.5,
SQLite), with two schemas `crm` and `sales` that each hold `customers`,
`orders` and `products`, keys from one schema to the other, and a key of
two columns declared in another order than the key it references:

- **What already works**, and had no test: `o` matches every column of
  the key (`WHERE "sku" = 'A' AND "region" = 'us'`, one row, not the
  three that share a column), opens the table in the schema the key
  names and not the one of the same name beside it, and opens nothing
  when one column of the key is NULL. `O` finds the keys of both
  `orders` tables and opens the right one. SQLite's `REFERENCES t`
  without columns, on a key of two columns, uses the primary key in its
  order.
- **What does not**: the four tasks below.

| # | Task | Status |
|---|---|---|
| 32.1 | DuckDB: a key is read once when another database is attached | Done |
| 32.2 | The list of referencing tables says which schema | Done |
| 32.3 | A key's mark in the header says which schema | Done |
| 32.4 | The diagram tells tables of the same name apart | Done |
| 32.5 | Tests on every database for keys of several columns and across schemas | Done |

## 32.1 DuckDB: a key is read once when another database is attached

The queries that read keys from `information_schema` (DuckDB, and
databases reached through ODBC or a plugin without a dialect) join its
views on the constraint's name and schema, never on its catalog. With a
second DuckDB database attached that has a table of the same name in a
schema of the same name (a copy of the file is enough), every column of
a key comes back several times: `o` then runs `WHERE "region" = 'us' AND
"region" = 'us' AND …`, the structure lists the key's columns repeated,
and `O` mixes in the other database's keys.

Each key is read once, from the database the table is in, both ways
(the keys of a table, the keys that reference it).

Done when: with a copy attached, `o` on a key of two columns runs a
condition with two parts, the structure shows the key with two columns,
`O` lists the keys of that database only, and tests on a real DuckDB
with a database attached fail without the change.

Done: the joins between `table_constraints`, `key_column_usage` and
`referential_constraints` match the catalog as well as the name and
schema, for a table's keys, its primary key (which had the same fault:
each column twice) and the keys that reference it, which are also
limited to the catalog of the table's path. DuckDB has these columns;
a database reached through ODBC or a plugin may not, and is asked again
without them when it refuses, so that an `information_schema` without
catalogs keeps its keys (and one without keys at all still shows none,
not an error). `duckdb_constraints()` was the other way: it gives
both lists of columns in order, but the generic path shares the fault
and needs the fix anyway, and one query for both keeps one thing to
test. Tests:
`keys_are_read_from_their_own_database` in the DuckDB adapter (an
in-memory database with another attached, both with `crm` and `sales`;
it fails without the change, first on the primary key read as
`order_id, order_id, line, line`) and
`keys_are_read_without_catalog_columns` in core, for the fallback.

## 32.2 The list of referencing tables says which schema

`O` on a `crm.customers` row lists `orders.customer_id` twice: once for
`crm.orders`, once for `sales.orders`, with nothing to tell them apart.
Each opens the right table; the reader cannot know which before.

An entry names the schema (the database on MySQL and MariaDB) when the
referencing table is not in the schema of the row's own table:
`orders.customer_id` and `sales.orders.customer_id`.

Done when: the two entries read differently, an entry for a table in the
row's own schema reads as now, and a test covers both.

Done: an entry is `schema.table.columns` when the referencing table's
schema (its database on MySQL and MariaDB, where the catalog has no
schema level) is not the one of the row's table, `table.columns`
otherwise; SQLite names no schema, so its entries are unchanged. The
row's schema is read from its path the way the jump already replaces
it, so the label and the table opened agree. Tested by
`an_entry_names_the_schema_only_when_it_differs`, and through the app
on Postgres in 32.5.

## 32.3 A key's mark in the header says which schema

The header marks a key column `→ customers`. When the key goes to
another schema it is marked the same way, even when a `customers` table
sits in the row's own schema. The structure view already writes
`crm.customers` there; the header does the same: `→ crm.customers` when
the referenced table is in another schema (or database, on MySQL and
MariaDB), `→ customers` otherwise.

Done when: the mark names the schema only when it differs, tested.

Done: the mark is built from the key's `ref_schema`, which the catalog
queries already leave empty when the referenced table is in the table's
own schema (or database), as the structure view does. A mark longer
than its column is cut where it is drawn, like any other. Tested by
`a_key_mark_names_the_schema_only_when_it_differs`, and through the app
on Postgres in 32.5.

## 32.4 The diagram tells tables of the same name apart

A diagram of a whole MySQL or MariaDB connection goes through its
databases. Tried on the fixture above:

- the system databases (`mysql`, `sys`, `performance_schema`,
  `information_schema`) are drawn too: 160 tables. System schemas are
  left out on Postgres; a system database is not;
- `crm.customers` and `sales.customers` are both labelled `customers`,
  in the drawing and in the Mermaid text, where two entities of one name
  are one entity;
- 2 keys are drawn of the 4 there are: a key to another database is
  dropped, and a key to a table of its own database is linked to the
  first table of that name, whichever database it is in.

The diagram only knows a table's schema, which MySQL does not have (its
databases are the level above). The same happens wherever a diagram
spans two databases whose schemas share a name: DuckDB with a database
attached, SQL Server.

- A system database is left out, as a system schema is.
- A key links to the table it references: in the key's schema or
  database when it names one, else beside the table that has the key.
  Never to another table of that name.
- When the tables drawn are not all in one schema of one database, a
  table's label says what differs: the schema, or the database, or both
  (`crm.customers`; with two DuckDB databases, `other.sales.orders`).
  One schema of one database: names alone, as now.
- `:erd crm.customers+` finds the table on MySQL as it does on Postgres.
- The Mermaid text still reads back as the same diagram.

Done when: on the MySQL fixture the diagram of the connection draws the
tables of `crm` and `sales` only, with 4 keys, each between the right
two tables, the labels tell the same-named tables apart, the same
diagram on Postgres is unchanged, and tests cover it (the model in
core, and one real server spanning two databases).

Done: a diagram's table knows its database as well as its schema, both
from its catalog path. A key resolves to the table of its name in the
schema it names (the holder's schema replaced), or on MySQL and MariaDB,
which have no schema level, in the database it names (the holder's
database replaced); else beside the holder. Labels: the name alone in
one schema of one database; `schema.table` across schemas of one
database; across databases, the database first and then the schema
when there is one (`crm.customers` on MySQL, `other.main.orders` on
DuckDB): the schema is kept whenever the databases differ, so no label
reads as either level. A pick names a table by any of those forms
(`table`, `schema.table`, `database.table` where there is no schema,
`database.schema.table` where there is), and every label finds its own
table. The Mermaid reader is unchanged: a label with a database reads
back as a schema of that longer name, which writes the same text and
links the same tables. On the MySQL and MariaDB fixtures the
connection's diagram shows 7 tables and 4 keys, each between the right
two tables; on Postgres it reads exactly as before.

Found by using it: a diagram drawn around a table relabels its tables by
what it shows: around `crm.orders` on MySQL (all in `crm`) the boxes say
`customers` and `orders`, as a Postgres diagram around a table in one
schema already did.

## 32.5 Tests on every database for keys of several columns and across schemas

What was tried by hand becomes tests, so that it stays true. One fixture
per database, of the shape above (two schemas or databases, tables of
the same name in each, a key from one to the other, a key of two columns
declared in another order than the key it references, a row with one
key column NULL, rows that share one of the key's columns):

- **What is read** (`table_info`, `referencing`): the key's columns
  paired in order with the referenced ones, the referenced schema, both
  same-named referencing tables told apart. Postgres, MySQL (MariaDB
  reads the same views), DuckDB, SQLite, SQL Server.
- **Through the app** (`o` and `O` as keys, the statement that is run
  and the rows that come back): Postgres and SQLite, as the existing
  tests of `o` and `O` do.

Each test is checked against a deliberate break (one column of the key
dropped from the condition; the schema dropped from the target) before
it is trusted.

Done when: the tests exist, run in CI, and each fails against its break.

Done: what is read is tested by `keys_across_schemas` (Postgres, and
inside the SQL Server test's run), `keys_across_databases` (MySQL; CI
also runs it on MariaDB 11), `keys_are_read_from_their_own_database`
(DuckDB, from 32.1) and `keys_of_several_columns` (SQLite). Through the
app, `jump_tests.rs` has `postgres_keys_across_schemas` and
`sqlite_keys_of_two_columns`, pressing `o` and `O` and checking the
statement run and the rows shown: the key of two columns from either of
its columns, rows that share one column of it, a row with one column
NULL (no tab opens), a key into the other schema with a table of that
name beside the row's, the header marks, and `O` listing both `orders`
tables with different labels, each opening its own rows. Each test was
run against these breaks, one at a time, and failed where it should:
one column of the key dropped from the condition of `o`, and of `O`
(both app tests); the schema dropped from the target of `o`, and of `O`
(the Postgres app test); 32.2's label and 32.3's mark reverted
(Postgres app test); a key read with its first column only (every test,
SQL Server included); the referenced schema dropped (Postgres, MySQL,
SQL Server, Postgres app test); the referencing table's schema dropped
(Postgres, MySQL, DuckDB, SQL Server, Postgres app test); SQLite's
`REFERENCES t` filled in column order instead of key order (both SQLite
tests); 32.1's catalog joins removed (DuckDB).

Found by using it: DuckDB cannot have a key across schemas or databases,
so its test covers the attached database rather than a second schema.
The first SQLite app fixture declared the referenced table's columns in
the order of its primary key, and so passed with `REFERENCES t` filled
in column order; the columns are now declared in the other order.
