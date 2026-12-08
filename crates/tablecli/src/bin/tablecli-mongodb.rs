//! MongoDB as a tablecli plugin: the MongoDB adapter served over the plugin
//! protocol. A plugin rather than built in, because the driver adds 2.7 MB
//! to the binary (ADR 0021).

fn main() -> std::process::ExitCode {
    tablecli_plugin::server::main(&tablecli_mongodb::MongoAdapter)
}
