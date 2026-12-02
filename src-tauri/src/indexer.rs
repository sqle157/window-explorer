//! Client of the elevated indexer: asks it which paths match a query. The
//! indexer may not be running at all; every failure here means "search some
//! other way", never an error to show.

use crate::listing::Entry;
use crate::search::Found;
use serde::Deserialize;
use std::fs::OpenOptions;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

/// Must match the indexer's: the protocol version is part of the name.
const PIPE: &str = r"\\.\pipe\explorer-indexer-v1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hit {
    path: String,
    is_dir: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Reply {
    Found { hits: Vec<Hit>, truncated: bool },
    Error { error: String },
}

/// The largest reply worth reading: far above 500 paths, far below "all of memory".
const MAX_REPLY: usize = 16 << 20;
/// Read, and write data only: FILE_GENERIC_READ | FILE_WRITE_DATA. Plain
/// "write" also asks to create pipe instances, which the indexer refuses.
const READ_AND_WRITE_DATA: u32 = 0x12008b;
/// SECURITY_IDENTIFICATION: whatever serves the pipe may learn who we are but
/// may not act as us.
const IDENTIFY_ONLY: u32 = 0x10000;

/// The index knows a path and whether it is a folder; the rest of the row is
/// read here. A path that cannot be read (gone since, or in a folder this user
/// may not open) keeps its name and shows blanks.
fn entry(hit: Hit) -> Entry {
    let meta = std::fs::metadata(&hit.path).ok();
    Entry {
        name: Path::new(&hit.path).file_name().map_or_else(
            || hit.path.clone(),
            |name| name.to_string_lossy().into_owned(),
        ),
        is_dir: hit.is_dir,
        size: meta.as_ref().map_or(0, |m| m.len()),
        modified_ms: meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_millis() as u64),
        path: hit.path,
    }
}

/// One question and its answer, as frames: a 4-byte little-endian length, then JSON.
fn exchange(stream: &mut (impl Read + Write), query: &str, limit: usize) -> Result<Found> {
    let invalid = |why: String| Error::new(ErrorKind::InvalidData, why);
    let request = serde_json::json!({ "query": query, "limit": limit }).to_string();
    stream.write_all(&(request.len() as u32).to_le_bytes())?;
    stream.write_all(request.as_bytes())?;

    let mut len = [0u8; 4];
    stream.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_REPLY {
        return Err(invalid(format!("the indexer sent a {len}-byte reply")));
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body)?;
    match serde_json::from_slice(&body).map_err(|e| invalid(e.to_string()))? {
        Reply::Found { hits, truncated } => Ok(Found {
            hits: hits
                .into_iter()
                .filter(|hit| local(&hit.path))
                .take(limit)
                .map(entry)
                .collect(),
            truncated,
            folder_only: false,
        }),
        Reply::Error { error } => Err(invalid(error)),
    }
}

/// ERROR_PIPE_BUSY: the pipe exists but is not taking a client right now.
const PIPE_BUSY: i32 = 231;

/// Opens the pipe, waiting out the moment the indexer spends between hanging
/// up on one client and listening for the next: a search queued behind
/// another one opens the pipe exactly then. Gives up after about 100 ms.
fn when_free<T>(mut open: impl FnMut() -> Result<T>) -> Result<T> {
    for _ in 0..20 {
        match open() {
            Err(busy) if busy.raw_os_error() == Some(PIPE_BUSY) => {
                std::thread::sleep(std::time::Duration::from_millis(5))
            }
            other => return other,
        }
    }
    open()
}

/// The only shape the indexer sends: a drive letter, a colon, a backslash.
/// Whatever serves the pipe is not yet verified to be the indexer, and a
/// share path would make `entry` sign this user in to a host of its choosing.
fn local(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == br":\"
}

fn ask_at(pipe: &str, query: &str, limit: usize) -> Result<Found> {
    // The indexer serves one client at a time; a second connection would be
    // turned away as busy and look like "no indexer".
    // ponytail: no time limit. An indexer that stops answering holds every
    // later search here; the app can end it once it is the one starting it.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut stream = when_free(|| {
        OpenOptions::new()
            .access_mode(READ_AND_WRITE_DATA)
            .security_qos_flags(IDENTIFY_ONLY)
            .open(pipe)
    })?;
    exchange(&mut stream, query, limit)
}

/// Names matching `query` on every drive the indexer covers. `Err` when there
/// is no indexer, or it did not answer properly.
pub fn ask(query: &str, limit: usize) -> Result<Found> {
    ask_at(PIPE, query, limit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::tests::temp;
    use serde_json::json;
    use std::io::Cursor;

    /// The indexer's side of the conversation, held in memory.
    struct Wire {
        reply: Cursor<Vec<u8>>,
        asked: Vec<u8>,
    }

    impl Read for Wire {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            self.reply.read(buf)
        }
    }

    impl Write for Wire {
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            self.asked.write(buf)
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    fn frame(body: &str) -> Vec<u8> {
        [&(body.len() as u32).to_le_bytes()[..], body.as_bytes()].concat()
    }

    fn wire(reply: Vec<u8>) -> Wire {
        Wire {
            reply: Cursor::new(reply),
            asked: Vec::new(),
        }
    }

    #[test]
    fn asks_and_reads_the_hits() {
        let gone = r"Q:\no-such-drive\Báo cáo.txt";
        let reply = json!({ "hits": [{ "path": gone, "isDir": false }], "truncated": true });
        let mut wire = wire(frame(&reply.to_string()));

        let found = exchange(&mut wire, "báo", 500).unwrap();

        assert_eq!(
            wire.asked,
            frame(&json!({ "query": "báo", "limit": 500 }).to_string())
        );
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].path, gone);
        assert!(found.truncated);
        assert!(!found.folder_only);
    }

    #[test]
    fn keeps_only_local_paths_and_no_more_than_asked() {
        // Whatever serves the pipe is not trusted to be the indexer: a share
        // path would make this process sign in to a host of the sender's choosing.
        let hit = |path: &str| json!({ "path": path, "isDir": false });
        let hits = [
            hit(r"\\host\share\a.txt"),
            hit(r"Q:\a.txt"),
            hit(r"\\?\Q:\b.txt"),
            hit(r"Q:c.txt"),
            hit(""),
            hit(r"q:\d.txt"),
            hit(r"Q:\e.txt"),
        ];
        let mut wire = wire(frame(&json!({ "hits": hits, "truncated": false }).to_string()));

        let found = exchange(&mut wire, "x", 2).unwrap();

        let paths: Vec<&str> = found.hits.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, [r"Q:\a.txt", r"q:\d.txt"]);
    }

    #[test]
    fn waits_out_a_pipe_that_is_between_clients() {
        let busy = || Error::from_raw_os_error(PIPE_BUSY);
        let mut tries = 0;
        let opened = when_free(|| {
            tries += 1;
            if tries < 3 { Err(busy()) } else { Ok(tries) }
        });
        assert_eq!(opened.unwrap(), 3);

        // Busy for good (another client holds it): gives up, and soon.
        let mut tries = 0;
        let gave_up = when_free(|| -> Result<()> {
            tries += 1;
            Err(busy())
        });
        assert_eq!(gave_up.unwrap_err().raw_os_error(), Some(PIPE_BUSY));
        assert!((2..=100).contains(&tries), "tried {tries} times");

        // Anything else is "no indexer" at once.
        let mut tries = 0;
        let absent = when_free(|| -> Result<()> {
            tries += 1;
            Err(Error::from(ErrorKind::NotFound))
        });
        assert!(absent.is_err());
        assert_eq!(tries, 1);
    }

    #[test]
    fn an_error_reply_is_an_error() {
        let mut wire = wire(frame(&json!({ "error": "not a query" }).to_string()));

        assert!(exchange(&mut wire, "x", 500).is_err());
    }

    #[test]
    fn a_reply_that_is_not_one_is_an_error() {
        for body in ["[]", r#"{"hits": 3, "truncated": false}"#, "not json"] {
            assert!(
                exchange(&mut wire(frame(body)), "x", 500).is_err(),
                "took {body}"
            );
        }
        // A reply cut short.
        let whole = frame(&json!({ "hits": [], "truncated": false }).to_string());
        assert!(exchange(&mut wire(whole[..whole.len() - 1].to_vec()), "x", 500).is_err());
    }

    #[test]
    fn an_oversized_reply_is_refused() {
        // Claims 4 GB and sends none of it: reading the body must not be attempted.
        let mut wire = wire(u32::MAX.to_le_bytes().to_vec());

        let refused = exchange(&mut wire, "x", 500).unwrap_err();

        assert_eq!(refused.kind(), std::io::ErrorKind::InvalidData);
    }

    #[test]
    fn no_indexer_is_an_error() {
        let nobody = format!(
            r"\\.\pipe\explorer-indexer-test-{}-nobody",
            std::process::id()
        );

        assert!(ask_at(&nobody, "x", 500).is_err());
    }

    #[test]
    fn a_hit_becomes_a_row_with_size_and_time() {
        let dir = temp("hit-row");
        let file = dir.join("Report.txt");
        std::fs::write(&file, "12345").unwrap();
        let path = |p: &std::path::Path| p.to_string_lossy().into_owned();

        let there = entry(Hit {
            path: path(&file),
            is_dir: false,
        });
        let folder = entry(Hit {
            path: path(&dir),
            is_dir: true,
        });
        let gone = entry(Hit {
            path: path(&dir.join("gone.txt")),
            is_dir: false,
        });
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(
            (there.name.as_str(), there.size, there.is_dir),
            ("Report.txt", 5, false)
        );
        assert_eq!(there.path, path(&file));
        assert!(there.modified_ms > 0);
        assert!(folder.is_dir);
        assert_eq!(
            (gone.name.as_str(), gone.size, gone.modified_ms),
            ("gone.txt", 0, 0)
        );
    }
}
