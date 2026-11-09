//! ODBC as a tablecli plugin: any database with an ODBC driver. A plugin
//! rather than built in, because it links the ODBC driver manager (unixODBC
//! on Linux and macOS), which tablecli itself shouldn't require.

fn main() -> std::process::ExitCode {
    tablecli_plugin::server::main(&tablecli_odbc::OdbcAdapter)
}
