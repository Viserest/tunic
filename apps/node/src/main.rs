//! The `tunic` daemon: every feature, switched by settings (`tunic --help`).
fn main() -> std::process::ExitCode {
    tunic_facade::cli::main_with(tunic_facade::App::standard())
}
