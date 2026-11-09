# 07 — MySQL / MariaDB adapter

## Scope
- `mysql_async` with rustls.
- Options: host, port (3306), database, user, password (Secret), TLS mode.
- URL parsing for `mysql://` and `mariadb://`.
- Catalog via `information_schema`: databases → tables / views / routines →
  columns, indexes. DDL via `SHOW CREATE`.
- Cancellation by opening a side connection and issuing `KILL QUERY <id>`.

## Done when
Integration tests run when `TABLECLI_TEST_MYSQL_URL` is set.
