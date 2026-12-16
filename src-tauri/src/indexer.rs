//! Client of the elevated indexer: asks it which paths match a query. The
//! indexer may not be running at all; every failure here means "search some
//! other way", never an error to show.

use crate::listing::Entry;
use crate::search::Found;
use serde::Deserialize;
use std::fs::OpenOptions;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
use windows_sys::Win32::System::Threading::GetProcessId;
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};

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
        online: meta.as_ref().is_some_and(crate::listing::online),
        packed: false,
        name: Path::new(&hit.path).file_name().map_or_else(
            || hit.path.clone(),
            |name| name.to_string_lossy().into_owned(),
        ),
        is_dir: hit.is_dir,
        size: meta.as_ref().map_or(0, |m| m.len()),
        // Of the entry itself, as a listing has it: a hidden link stays
        // hidden whatever it leads to.
        hidden: std::fs::symlink_metadata(&hit.path).is_ok_and(|m| crate::listing::hidden(&m)),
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

/// What `start` asks the shell to do.
#[derive(Debug, PartialEq)]
struct Launch {
    verb: &'static str,
    file: PathBuf,
    arguments: String,
    show: i32,
}

/// Elevated ("runas" is what raises the UAC prompt), with no window, serving
/// every fixed drive until process `app` ends.
fn launch(exe: &Path, app: u32) -> Launch {
    Launch {
        verb: "runas",
        file: exe.to_path_buf(),
        arguments: format!("serve {app}"),
        show: 0, // SW_HIDE
    }
}

/// The indexer in `dir`, if it is there.
fn beside(dir: &Path) -> Option<PathBuf> {
    Some(dir.join("indexer.exe")).filter(|exe| exe.is_file())
}

/// Process id of the indexer this app started, once it has.
static STARTED: OnceLock<u32> = OnceLock::new();

/// Starts the indexer elevated, which asks the user through a UAC prompt.
/// Declined, missing or failed: nothing is started and every search walks
/// folders, as it does while the indexer is still loading.
// ponytail: an indexer that dies is not started again: that would be a UAC
// prompt out of nowhere. A button for it is the upgrade.
pub fn start() {
    let app_dir = std::env::current_exe().ok();
    let found = app_dir.as_deref().and_then(Path::parent).and_then(beside);
    // A development build has no indexer beside it; use the one this repo builds.
    #[cfg(debug_assertions)]
    let found = found.or_else(|| {
        beside(Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\indexer\target\release"
        )))
    });
    let Some(exe) = found else { return };
    let request = launch(&exe, std::process::id());

    let wide = |text: &std::ffi::OsStr| -> Vec<u16> { text.encode_wide().chain([0]).collect() };
    let (verb, file, arguments) = (
        wide(request.verb.as_ref()),
        wide(request.file.as_os_str()),
        wide(request.arguments.as_ref()),
    );
    // SAFETY: a zeroed SHELLEXECUTEINFOW is its documented empty state.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    // Hand back the process, and finish before returning: this thread has no
    // message loop for the shell to finish on later. No error box from the
    // shell either: an indexer that cannot be started is not worth a dialog.
    info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    info.lpVerb = verb.as_ptr();
    info.lpFile = file.as_ptr();
    info.lpParameters = arguments.as_ptr();
    info.nShow = request.show;
    // SAFETY: `info` is filled in as documented and its strings are
    // NUL-terminated and outlive the call.
    if unsafe { ShellExecuteExW(&mut info) } == 0 || info.hProcess.is_null() {
        return; // most often: the prompt was declined
    }
    // The handle is kept open for the life of the app, so this id cannot come
    // to mean some other process while searches compare against it.
    // SAFETY: `hProcess` is the live process handle the call above returned.
    let _ = STARTED.set(unsafe { GetProcessId(info.hProcess) });
}

fn ask_at(pipe: &str, server: Option<u32>, query: &str, limit: usize) -> Result<Found> {
    let Some(server) = server else {
        return Err(Error::new(ErrorKind::NotFound, "no indexer was started"));
    };
    // The indexer serves one client at a time; a second connection would be
    // turned away as busy and look like "no indexer".
    // ponytail: no time limit. An indexer that stops answering holds every
    // later search here, and a normal-rights app cannot end an elevated
    // process; a timed read is the fix if it ever happens.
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
    // Before a byte is sent: the pipe must be served by the process this app
    // started. Any process of this user could have taken the name first, to
    // read the queries and answer with paths of its choosing.
    let mut actual = 0;
    // SAFETY: the handle is `stream`'s, open here; `actual` receives one u32.
    if unsafe { GetNamedPipeServerProcessId(stream.as_raw_handle(), &mut actual) } == 0 {
        return Err(Error::last_os_error());
    }
    if actual != server {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            format!("the pipe is served by process {actual}, not the indexer"),
        ));
    }
    exchange(&mut stream, query, limit)
}

/// Names matching `query` on every drive the indexer covers. `Err` when there
/// is no indexer, or it did not answer properly.
pub fn ask(query: &str, limit: usize) -> Result<Found> {
    ask_at(PIPE, STARTED.get().copied(), query, limit)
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
    fn a_hit_says_whether_it_is_hidden() {
        let dir = crate::listing::tests::temp("hit-hidden");
        let (plain, hidden) = (dir.join("plain.txt"), dir.join("hidden.txt"));
        std::fs::write(&plain, "").unwrap();
        std::fs::write(&hidden, "").unwrap();
        crate::listing::tests::mark(&hidden, "+h");
        let hit = |path: &Path| Hit { path: path.to_string_lossy().into_owned(), is_dir: false };

        let got = [entry(hit(&plain)).hidden, entry(hit(&hidden)).hidden, entry(hit(&dir.join("gone.txt"))).hidden];
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(got, [false, true, false]);
    }

    #[test]
    fn a_hit_says_whether_it_is_kept_online_only() {
        let dir = crate::listing::tests::temp("hit-online");
        let (here, cloud) = (dir.join("here.txt"), dir.join("cloud.txt"));
        std::fs::write(&here, "").unwrap();
        std::fs::write(&cloud, "").unwrap();
        crate::listing::tests::mark(&cloud, "+o");
        let hit = |path: &Path| Hit { path: path.to_string_lossy().into_owned(), is_dir: false };

        let got = [entry(hit(&here)).online, entry(hit(&cloud)).online];
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(got, [false, true]);
    }

    #[test]
    fn a_hidden_link_is_hidden_whatever_it_leads_to() {
        let dir = crate::listing::tests::temp("hit-hidden-link");
        let (real, link) = (dir.join("real"), dir.join("link"));
        std::fs::create_dir(&real).unwrap();
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&real).output().unwrap();
        assert!(made.status.success(), "mklink failed: {made:?}");
        // /L: the link itself, not the folder it leads to.
        let marked = std::process::Command::new("attrib").args(["+h", "/L"]).arg(&link).output().unwrap();
        assert!(marked.status.success() && marked.stdout.is_empty(), "attrib failed: {marked:?}");

        let got = entry(Hit { path: link.to_string_lossy().into_owned(), is_dir: true }).hidden;
        std::fs::remove_dir(&link).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        assert!(got);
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
        let mut wire = wire(frame(
            &json!({ "hits": hits, "truncated": false }).to_string(),
        ));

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

        assert!(ask_at(&nobody, Some(std::process::id()), "x", 500).is_err());
    }

    /// A pipe served by this test process, as a stand-in for the indexer's.
    fn serve(test: &str) -> (String, std::fs::File) {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE};

        let name = format!(
            r"\\.\pipe\explorer-indexer-test-{}-{test}",
            std::process::id()
        );
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: the name is NUL-terminated; the handle is owned by the `File`.
        let pipe = unsafe {
            let handle = CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE,
                1,
                1 << 16,
                1 << 16,
                0,
                std::ptr::null(),
            );
            assert_ne!(handle, INVALID_HANDLE_VALUE);
            std::fs::File::from_raw_handle(handle)
        };
        (name, pipe)
    }

    /// Everything a client sent before it hung up.
    fn sent(mut pipe: std::fs::File) -> Vec<u8> {
        let mut bytes = Vec::new();
        let _ = pipe.read_to_end(&mut bytes);
        bytes
    }

    #[test]
    fn asks_a_pipe_served_by_the_indexer_it_started() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Pipes::ConnectNamedPipe;
        let (name, mut pipe) = serve("mine");
        let reply =
            json!({ "hits": [{ "path": r"Q:\a.txt", "isDir": false }], "truncated": false });

        let found = std::thread::scope(|scope| {
            scope.spawn(|| {
                // First: a read before the client is there fails, and the
                // client would then wait for its answer forever.
                // SAFETY: the handle is `pipe`'s, open here, opened for blocking use.
                unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) };
                // Answer once the question has arrived: its length, then that many bytes.
                let mut len = [0u8; 4];
                pipe.read_exact(&mut len).unwrap();
                pipe.read_exact(&mut vec![0u8; u32::from_le_bytes(len) as usize])
                    .unwrap();
                pipe.write_all(&frame(&reply.to_string())).unwrap();
            });
            ask_at(&name, Some(std::process::id()), "a", 500)
        });

        assert_eq!(found.unwrap().hits[0].path, r"Q:\a.txt");
    }

    #[test]
    fn refuses_a_pipe_served_by_another_process() {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::Pipes::ConnectNamedPipe;
        let (name, mut pipe) = serve("theirs");

        let (refused, received) = std::thread::scope(|scope| {
            // Takes whatever the client sends first, then hangs up: a client
            // that did send its query fails here instead of waiting forever.
            let server = scope.spawn(move || {
                // SAFETY: the handle is `pipe`'s, open here, opened for blocking use.
                unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) };
                pipe.read(&mut [0u8; 4]).unwrap_or(0)
            });
            let refused = ask_at(&name, Some(std::process::id() + 4), "secret words", 500);
            (refused, server.join().unwrap())
        });

        assert_eq!(refused.unwrap_err().kind(), ErrorKind::PermissionDenied);
        // Not one byte of the query reached whoever holds the name.
        assert_eq!(received, 0);
    }

    #[test]
    fn refuses_every_pipe_when_no_indexer_was_started() {
        let (name, pipe) = serve("none");

        let refused = ask_at(&name, None, "secret words", 500);

        assert_eq!(refused.unwrap_err().kind(), ErrorKind::NotFound);
        // The pipe was not even opened: a client can still take its one instance.
        drop(
            OpenOptions::new()
                .access_mode(READ_AND_WRITE_DATA)
                .open(&name)
                .unwrap(),
        );
        assert_eq!(sent(pipe), b"");
    }

    #[test]
    fn finds_the_indexer_beside_the_app() {
        let dir = temp("beside");
        let nothing = beside(&dir);
        std::fs::write(dir.join("indexer.exe"), "").unwrap();
        let there = beside(&dir);
        std::fs::remove_dir_all(&dir).unwrap();

        assert_eq!(nothing, None);
        assert_eq!(there, Some(dir.join("indexer.exe")));
    }

    #[test]
    fn starts_it_elevated_to_serve_and_watch_this_app() {
        let exe = Path::new(r"C:\apps\explorer\indexer.exe");

        assert_eq!(
            launch(exe, 1234),
            Launch {
                verb: "runas", // elevated: this is what raises the UAC prompt
                file: exe.to_path_buf(),
                arguments: "serve 1234".into(),
                show: 0, // hidden: the indexer has no window worth seeing
            }
        );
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
