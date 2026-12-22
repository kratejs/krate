use std::process::ExitCode;

fn main() -> ExitCode {
    krate_shell::cli::main(std::env::args_os().skip(1).collect(), &[])
}
