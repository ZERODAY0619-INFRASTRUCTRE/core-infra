#![forbid(unsafe_code)]

mod application;
mod infrastructure;
#[cfg(test)]
mod tests;

use std::env;
use std::io;

fn main() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [flag, path] if flag == "--config" && path == infrastructure::files::SOURCE => {
            application::launch::serve()
        }
        _ => infrastructure::router::passthrough(&args),
    }
}
