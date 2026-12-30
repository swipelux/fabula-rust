//! `fabula`, with the modules it comes with.

fn main() -> std::process::ExitCode {
    fabula_cli::main(&fabula_modules::all())
}
