//! Query-only file name index. It reads NTFS volumes and answers "which paths
//! match this text"; it never opens, writes, deletes or runs a file for anyone.
//!
//! Usage: indexer serve <app process id> [drive letters]
//!        indexer <drive letters> <limit> <query>...
//! Example: indexer serve 1234
//!          indexer CD 500 "annual report" "papers\ .pdf"

mod index;
mod journal;
mod record;
mod serve;
mod volume;
mod watch;

use index::Index;
use journal::Journal;
use std::io::Write;
use std::process::ExitCode;
use std::sync::RwLock;
use std::time::Instant;

/// Indexes each of `drives`, reporting how it went. Drives that fail are left
/// out. With each index comes its volume's change journal, opened before the
/// read began, or `None` if the volume keeps none.
fn load(drives: &str) -> Vec<(RwLock<Index>, Option<Journal>)> {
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
                    // Before the read, so nothing that changes during it is missed.
                    let journal = Journal::open(drive);
                    (volume::load(drive), journal, started.elapsed())
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join().expect("a load thread panicked"))
            .collect()
    });
    let mut indexes = Vec::new();
    for (result, journal, took) in loaded {
        match result {
            Ok(index) => {
                println!(
                    "{}: {} entries, {} more names through hard links, in {} ms",
                    index.drive(),
                    index.entries(),
                    index.aliases(),
                    took.as_millis()
                );
                if let Err(e) = &journal {
                    eprintln!(
                        "{}: changes will not be followed (no change journal: {e})",
                        index.drive()
                    );
                }
                indexes.push((RwLock::new(index), journal.ok()));
            }
            Err(e) => eprintln!("{e}"),
        }
    }
    println!("loaded in {} ms", started.elapsed().as_millis());
    indexes
}

/// Answers queries on the pipe until the process is ended, keeping each
/// index current from its volume's change journal meanwhile.
fn serve(loaded: Vec<(RwLock<Index>, Option<Journal>)>) -> ExitCode {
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
    let (indexes, journals): (Vec<_>, Vec<_>) = loaded.into_iter().unzip();
    std::thread::scope(|scope| {
        for (index, journal) in indexes.iter().zip(journals) {
            if let Some(journal) = journal {
                let drive = index.read().map_or('?', |index| index.drive());
                scope.spawn(move || journal::follow(drive, journal, index));
            }
        }
        loop {
            if let Err(e) = pipe.serve_one(&indexes) {
                eprintln!("client dropped: {e}");
            }
        }
    })
}

/// Answers each of `queries` on standard output.
fn print(indexes: &[RwLock<Index>], limit: usize, queries: &[String]) {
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

/// What the command line asks for.
#[derive(Debug, PartialEq)]
enum Mode {
    /// Answer on the pipe until process `app` ends. No drives means every fixed one.
    Serve { app: u32, drives: Option<String> },
    /// Answer the queries that follow on standard output.
    Print { drives: String, limit: usize },
}

fn parse(words: &[&str]) -> Option<Mode> {
    let drives = |letters: &str| letters.to_string();
    Some(match *words {
        ["serve", app] => Mode::Serve {
            app: app.parse().ok()?,
            drives: None,
        },
        ["serve", app, letters] => Mode::Serve {
            app: app.parse().ok()?,
            drives: Some(drives(letters)),
        },
        [letters, limit, _, ..] => Mode::Print {
            drives: drives(letters),
            limit: limit.parse().ok()?,
        },
        _ => return None,
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let Some(mode) = parse(&words) else {
        eprintln!("usage: indexer serve <app process id> [drive letters]");
        eprintln!("       indexer <drive letters> <limit> <query>...");
        return ExitCode::from(2);
    };
    match mode {
        Mode::Serve { app, drives } => {
            // From the first moment, loading included: an indexer whose app
            // has gone has nobody to answer.
            std::thread::spawn(move || {
                watch::until_gone(app);
                std::process::exit(0);
            });
            let drives = drives.unwrap_or_else(|| volume::fixed_drives().into_iter().collect());
            let indexes = load(&drives);
            if indexes.is_empty() {
                return ExitCode::FAILURE;
            }
            serve(indexes)
        }
        Mode::Print { drives, limit } => {
            let indexes = load(&drives);
            if indexes.is_empty() {
                return ExitCode::FAILURE;
            }
            // A snapshot: the journals are not followed.
            let indexes: Vec<_> = indexes.into_iter().map(|(index, _)| index).collect();
            print(&indexes, limit, &args[2..]);
            ExitCode::SUCCESS
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_takes_the_app_to_watch_and_optional_drives() {
        let serve = |app, drives: Option<&str>| {
            Some(Mode::Serve {
                app,
                drives: drives.map(String::from),
            })
        };
        assert_eq!(parse(&["serve", "1234"]), serve(1234, None));
        assert_eq!(parse(&["serve", "1234", "CD"]), serve(1234, Some("CD")));

        for bad in [
            &["serve"][..],
            &["serve", "x"],
            &["serve", "CD"],
            &["serve", "-1"],
            &[],
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_print_mode_still_reads_its_arguments() {
        let print = Some(Mode::Print {
            drives: "CD".into(),
            limit: 500,
        });
        assert_eq!(parse(&["CD", "500", "report"]), print);
        assert_eq!(parse(&["CD", "500", "annual report", "papers"]), print);

        for bad in [&["CD", "500"][..], &["CD", "many", "report"], &["CD"]] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }
}
