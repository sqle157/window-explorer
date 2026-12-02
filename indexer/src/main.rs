//! Query-only file name index. It reads NTFS volumes and prints matching
//! paths; it never opens, writes, deletes or runs a file for anyone.
//!
//! Usage: indexer <drive letters> <limit> <query>...
//! Example: indexer CD 500 "annual report" "papers\ .pdf"

mod index;
mod record;
mod volume;

use std::io::Write;
use std::process::ExitCode;
use std::time::Instant;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(drives), Some(Ok(limit))) = (args.first(), args.get(1).map(|n| n.parse::<usize>()))
    else {
        eprintln!("usage: indexer <drive letters> <limit> <query>...");
        return ExitCode::from(2);
    };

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
    if indexes.is_empty() {
        return ExitCode::FAILURE;
    }
    println!("loaded in {} ms", started.elapsed().as_millis());

    let mut out = std::io::stdout().lock();
    for query in &args[2..] {
        let started = Instant::now();
        let (mut hits, mut truncated) = (Vec::new(), false);
        for index in &indexes {
            let found = index.search(query, limit - hits.len());
            hits.extend(found.hits);
            truncated |= found.truncated;
        }
        let took = started.elapsed();
        let more = if truncated { ", more exist" } else { "" };
        let _ = writeln!(
            out,
            "\n\"{query}\": {} hits{more} in {:.1} ms",
            hits.len(),
            took.as_secs_f64() * 1e3
        );
        for hit in hits {
            let _ = writeln!(out, "{}{}", hit.path, if hit.is_dir { "\\" } else { "" });
        }
    }
    ExitCode::SUCCESS
}
