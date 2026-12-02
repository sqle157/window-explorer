//! Query-only file name index. It reads NTFS volumes and answers "which paths
//! match this text"; it never opens, writes, deletes or runs a file for anyone.
//!
//! Usage: indexer serve <drive letters>
//!        indexer <drive letters> <limit> <query>...
//! Example: indexer serve CD
//!          indexer CD 500 "annual report" "papers\ .pdf"

mod index;
mod record;
mod serve;
mod volume;

use index::Index;
use std::io::Write;
use std::process::ExitCode;
use std::time::Instant;

/// Indexes each of `drives`, reporting how it went. Drives that fail are left out.
fn load(drives: &str) -> Vec<Index> {
    // Each drive once, however it was typed: "Cc" must not load C: twice.
    let mut drives: Vec<char> = drives.to_ascii_uppercase().chars().collect();
    drives.sort_unstable();
    drives.dedup();

    let started = Instant::now();
    // One thread per drive: each spends most of its time waiting on its own disk.
    let loaded: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = drives
            .into_iter()
            .map(|drive| {
                scope.spawn(move || {
                    let started = Instant::now();
                    (volume::load(drive), started.elapsed())
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("a load thread panicked"))
            .collect()
    });
    let mut indexes = Vec::new();
    for (result, took) in loaded {
        match result {
            Ok(index) => {
                println!(
                    "{}: {} entries, {} more names through hard links, in {} ms",
                    index.drive(),
                    index.entries(),
                    index.aliases(),
                    took.as_millis()
                );
                indexes.push(index);
            }
            Err(e) => eprintln!("{e}"),
        }
    }
    println!("loaded in {} ms", started.elapsed().as_millis());
    indexes
}

/// Answers queries on the pipe until the process is ended.
fn serve(indexes: &[Index]) -> ExitCode {
    let mut pipe = match serve::Pipe::create(serve::PIPE) {
        Ok(pipe) => pipe,
        Err(e) => {
            eprintln!(
                "cannot serve on {}: {e} (is another indexer running?)",
                serve::PIPE
            );
            return ExitCode::FAILURE;
        }
    };
    println!("serving on {}", serve::PIPE);
    loop {
        if let Err(e) = pipe.serve_one(indexes) {
            eprintln!("client dropped: {e}");
        }
    }
}

/// Answers each of `queries` on standard output.
fn print(indexes: &[Index], limit: usize, queries: &[String]) {
    let mut out = std::io::stdout().lock();
    for query in queries {
        let started = Instant::now();
        let found = index::search_all(indexes, query, limit);
        let took = started.elapsed();
        let more = if found.truncated { ", more exist" } else { "" };
        let _ = writeln!(
            out,
            "\n\"{query}\": {} hits{more} in {:.1} ms",
            found.hits.len(),
            took.as_secs_f64() * 1e3
        );
        for hit in found.hits {
            let _ = writeln!(out, "{}{}", hit.path, if hit.is_dir { "\\" } else { "" });
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (drives, limit) = match words[..] {
        ["serve", drives] => (drives, None),
        [drives, limit, _, ..] if limit.parse::<usize>().is_ok() => (drives, limit.parse().ok()),
        _ => {
            eprintln!("usage: indexer serve <drive letters>");
            eprintln!("       indexer <drive letters> <limit> <query>...");
            return ExitCode::from(2);
        }
    };
    let indexes = load(drives);
    if indexes.is_empty() {
        return ExitCode::FAILURE;
    }
    match limit {
        None => serve(&indexes),
        Some(limit) => {
            print(&indexes, limit, &args[2..]);
            ExitCode::SUCCESS
        }
    }
}
