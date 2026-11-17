//! DuckDB as a tablecli plugin: the in-process DuckDB adapter, and the Files
//! adapter (folders and S3 buckets read by DuckDB), served over the plugin
//! protocol. Shipped next to `tablecli`, so the main binary doesn't
//! carry DuckDB (≈ 80% of its size) and DuckDB still works out of the box.

fn main() -> std::process::ExitCode {
    static ADAPTERS: [&dyn tablecli_core::Adapter; 2] = [
        &tablecli_duckdb::DuckDbAdapter,
        &tablecli_duckdb::FilesAdapter,
    ];
    tablecli_plugin::server::main_many(&ADAPTERS)
}
