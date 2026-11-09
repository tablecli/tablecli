# tablecli

A fast, portable terminal UI for browsing databases — one tool for SQLite,
Postgres, DuckDB, MySQL and more. Written in Rust with [ratatui](https://ratatui.rs).

> **Status:** early development. The name is provisional.

```
┌ Catalog ──────────┐┌ Editor ───────────────────────────────┐
│ ▾ local (sqlite)  ││ select * from users limit 100;        │
│   ▾ main          │└───────────────────────────────────────┘
│     ▸ users    t  │┌ Results · 100 rows · 3 ms ────────────┐
│     ▸ orders   t  ││ id int │ email text  │ created_at ts  │
│ ▸ prod (postgres) ││ 1      │ a@x.dev     │ 2026-02-01 …   │
└───────────────────┘└───────────────────────────────────────┘
```

## Goals

- **One binary, every database.** Adapters are compiled in; no runtime, no
  driver installs.
- **Fast.** Results stream in and only the visible rows are rendered.
- **Safe.** Saved connections remember everything except secrets, which live in
  the OS keychain (macOS first).
- **Easy to extend.** A new database is one small crate implementing two traits —
  see [`docs/adapters.md`](docs/adapters.md).

Inspired by a terminal SQL IDE,
other tools and
simple browsers.

## Documentation

- [Architecture](docs/architecture.md)
- [Plans and backlog](docs/plans/README.md)
- [Decision records](docs/decisions/README.md)
- [Changelog](CHANGELOG.md)

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you explicitly state otherwise,
any contribution you submit shall be dual licensed as above, without any
additional terms or conditions.
