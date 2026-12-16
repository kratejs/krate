//! Prints the client module compiled from a source file.
//!
//! cargo run -p krate-renderer --example client -- path/to/page.tsx

fn main() {
    let path = std::env::args().nth(1).expect("usage: client <file>");
    let src = std::fs::read_to_string(&path).expect("read source");
    match krate_renderer::client::compile_module(&path, &src) {
        Ok(m) => {
            print!("{}", m.code);
            for d in &m.diagnostics {
                eprintln!("{d:?}");
            }
        }
        Err(e) => {
            for d in e {
                eprintln!("{d:?}");
            }
            std::process::exit(1);
        }
    }
}
