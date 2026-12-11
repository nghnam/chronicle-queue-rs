//! `cq-dump <queue-dir> [--metadata]`: prints every excerpt of a queue (spec D-1).

use std::process::ExitCode;

use chronicle_queue::ChronicleQueue;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let metadata = args.iter().any(|a| a == "--metadata");
    let dirs: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let [dir] = dirs.as_slice() else {
        eprintln!("usage: cq-dump <queue-dir> [--metadata]");
        return ExitCode::from(2);
    };
    let queue = match ChronicleQueue::builder(dir.as_str())
        .read_only(true)
        .build()
    {
        Ok(q) => q,
        Err(e) => {
            eprintln!("cq-dump: {dir}: {e}");
            return ExitCode::FAILURE;
        }
    };
    match queue.dump(metadata) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("cq-dump: {dir}: {e}");
            ExitCode::FAILURE
        }
    }
}
