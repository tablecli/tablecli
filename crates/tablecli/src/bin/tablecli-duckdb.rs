//! DuckDB as a tablecli plugin: the in-process DuckDB adapter served over the
//! plugin protocol. Shipped next to `tablecli`, so the main binary doesn't
//! carry DuckDB (≈ 80% of its size) and DuckDB still works out of the box.

fn main() -> std::process::ExitCode {
    tablecli_plugin::server::main(&tablecli_duckdb::DuckDbAdapter)
}
