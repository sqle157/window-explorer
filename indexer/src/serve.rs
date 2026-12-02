//! Answers queries over a named pipe. The only thing a client can make this
//! process do is search the index: a request is query text and a limit.
//!
//! A frame is a 4-byte little-endian length followed by that many bytes of
//! JSON. Request: `{"query": "...", "limit": n}`. Reply: `{"hits": [{"path",
//! "isDir"}], "truncated": bool}` or `{"error": "..."}`.

use crate::index::{Index, search_all};
use serde::Deserialize;
use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::RwLock;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// The protocol version is part of the name: builds that disagree never connect.
pub const PIPE: &str = r"\\.\pipe\explorer-indexer-v1";
/// A request is a few words and a number; anything longer is not one.
const MAX_REQUEST: usize = 4096;
const MAX_LIMIT: u64 = 1000;

/// Everything a client may ask for. An unknown field is refused, not ignored:
/// this process must never grow a second meaning for a request by accident.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    query: String,
    limit: u64,
}

fn write_frame(stream: &mut impl Write, body: &[u8]) -> Result<()> {
    stream.write_all(&(body.len() as u32).to_le_bytes())?;
    stream.write_all(body)
}

fn refuse(stream: &mut impl Write, why: &str) -> Result<()> {
    write_frame(
        stream,
        serde_json::json!({ "error": why }).to_string().as_bytes(),
    )
}

/// Serves one client until it hangs up, or sends something that is not a
/// query. Such a client gets one error reply and no further hearing.
pub fn answer(stream: &mut (impl Read + Write), indexes: &[RwLock<Index>]) -> Result<()> {
    // A client that goes away, even mid-frame, is not an error here.
    let gone = |e: &Error| matches!(e.kind(), ErrorKind::UnexpectedEof | ErrorKind::BrokenPipe);
    loop {
        let mut len = [0u8; 4];
        match stream.read_exact(&mut len) {
            Err(e) if gone(&e) => return Ok(()),
            other => other?,
        }
        let len = u32::from_le_bytes(len) as usize;
        if len > MAX_REQUEST {
            return refuse(stream, "request too large");
        }
        let mut body = vec![0u8; len];
        match stream.read_exact(&mut body) {
            Err(e) if gone(&e) => return Ok(()),
            other => other?,
        }
        // Through `Value` first: serde would also accept the array `["x", 1]`
        // as a `Request`, and only the object form is the protocol.
        let request = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .filter(serde_json::Value::is_object)
            .and_then(|object| serde_json::from_value::<Request>(object).ok());
        let Some(request) = request else {
            return refuse(stream, "not a query");
        };
        let limit = request.limit.min(MAX_LIMIT) as usize;
        let found = search_all(indexes, &request.query, limit);
        write_frame(stream, &serde_json::to_vec(&found)?)?;
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The SID of the user this process runs as, in its `S-1-…` text form.
fn user_sid() -> Result<String> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo-handle of this process is always valid, and `token`
    // is a valid place for the new handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(Error::last_os_error());
    }
    // A TOKEN_USER and the SID it points to; u64s so the struct is aligned.
    let mut user = [0u64; 32];
    let mut needed = 0u32;
    // SAFETY: `token` is open, and the buffer pointer and its size in bytes describe `user`.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            user.as_mut_ptr().cast(),
            size_of_val(&user) as u32,
            &mut needed,
        )
    };
    let failed = Error::last_os_error();
    // SAFETY: `token` was opened above and is closed exactly once.
    unsafe { CloseHandle(token) };
    if ok == 0 {
        return Err(failed);
    }
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: on success the buffer starts with a TOKEN_USER whose SID
    // pointer leads into the same buffer, which outlives this call.
    if unsafe { ConvertSidToStringSidW((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut text) }
        == 0
    {
        return Err(Error::last_os_error());
    }
    // SAFETY: `text` is the NUL-terminated string the call above allocated;
    // it is read up to its terminator and then freed exactly once.
    unsafe {
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Ok(sid)
    }
}

/// The server end of the pipe: one instance, one client at a time.
pub struct Pipe(File);

impl Pipe {
    /// Creates the pipe `name`, failing if anything already serves that name.
    pub fn create(name: &str) -> Result<Pipe> {
        // Who may connect: SYSTEM, and the user this process runs as. That
        // user may read and write data but not create a further instance of
        // the pipe (0x12008b is FILE_GENERIC_READ | FILE_WRITE_DATA: plain
        // "generic write" would include it). The label lets a process of
        // normal integrity, and none below it, read and write a pipe an
        // elevated one owns.
        let sddl = format!(
            "D:P(A;;GA;;;SY)(A;;0x12008b;;;{})S:(ML;;NWNR;;;ME)",
            user_sid()?
        );
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: the string is NUL-terminated, 1 is SDDL_REVISION_1, and
        // `descriptor` receives a buffer that is freed below.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(&sddl).as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(Error::last_os_error());
        }
        let security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        // SAFETY: the name is NUL-terminated and `security` points at a
        // descriptor that lives until the call returns.
        let handle = unsafe {
            CreateNamedPipeW(
                wide(name).as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                1 << 16,
                1 << 16,
                0,
                &security,
            )
        };
        let failed = Error::last_os_error();
        // SAFETY: `descriptor` was allocated by the conversion above and is freed once.
        unsafe { LocalFree(descriptor) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(failed);
        }
        // SAFETY: `handle` is a pipe handle this function just created and owns.
        Ok(Pipe(unsafe { File::from_raw_handle(handle) }))
    }

    /// Waits for one client, answers it until it leaves, and hangs up.
    pub fn serve_one(&mut self, indexes: &[RwLock<Index>]) -> Result<()> {
        // SAFETY: the handle is this pipe's, open for as long as `self`; no
        // OVERLAPPED is passed because the pipe was opened for blocking use.
        if unsafe { ConnectNamedPipe(self.0.as_raw_handle(), std::ptr::null_mut()) } == 0 {
            let failed = Error::last_os_error();
            // A client that connected before the wait began is still a client.
            if failed.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32) {
                // A client that came and went before the wait began leaves
                // the instance closing; without a hang-up every later wait
                // would fail the same way.
                // SAFETY: as above.
                unsafe { DisconnectNamedPipe(self.0.as_raw_handle()) };
                return Err(failed);
            }
        }
        let answered = answer(&mut self.0, indexes);
        // ponytail: waits for the client to read what was sent, with no time
        // limit. A client that never reads holds the pipe; only this user's
        // own processes can connect, so it is left until it happens.
        let _ = self.0.sync_all();
        // SAFETY: as above. Hanging up makes the instance ready for the next client.
        unsafe { DisconnectNamedPipe(self.0.as_raw_handle()) };
        answered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{Name, Record};
    use serde_json::{Value, json};
    use std::io::Cursor;
    use std::os::windows::fs::OpenOptionsExt;

    /// A client's side of the conversation, held in memory.
    struct Wire {
        sent: Cursor<Vec<u8>>,
        received: Vec<u8>,
    }

    impl Read for Wire {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.sent.read(buf)
        }
    }

    impl Write for Wire {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.received.write(buf)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn frame(body: &[u8]) -> Vec<u8> {
        [&(body.len() as u32).to_le_bytes()[..], body].concat()
    }

    /// What the server replies when a client sends `sent`: each reply frame, parsed.
    fn replies(sent: Vec<u8>, indexes: &[RwLock<Index>]) -> (Vec<Value>, u64) {
        let mut wire = Wire {
            sent: Cursor::new(sent),
            received: Vec::new(),
        };
        answer(&mut wire, indexes).unwrap();
        let (mut frames, mut rest) = (Vec::new(), &wire.received[..]);
        while !rest.is_empty() {
            let len = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
            frames.push(serde_json::from_slice(&rest[4..4 + len]).unwrap());
            rest = &rest[4 + len..];
        }
        (frames, wire.sent.position())
    }

    /// An index of drive C: with `names` in its root, from record 30 on.
    fn index(names: &[&str]) -> Vec<RwLock<Index>> {
        let mut index = Index::new('C', 30 + names.len());
        for (i, name) in names.iter().enumerate() {
            let names = vec![Name {
                parent: 5,
                name: name.to_string(),
            }];
            index.add(
                30 + i,
                Record {
                    base: None,
                    is_dir: false,
                    names,
                },
            );
        }
        vec![RwLock::new(index)]
    }

    fn ask(query: &str, limit: u64) -> Vec<u8> {
        frame(
            json!({ "query": query, "limit": limit })
                .to_string()
                .as_bytes(),
        )
    }

    fn test_pipe(test: &str) -> String {
        format!(
            r"\\.\pipe\explorer-indexer-test-{}-{test}",
            std::process::id()
        )
    }

    /// Opens the pipe with the rights the app's core asks for (read, and
    /// write data only), waiting out the moment the server is between clients.
    fn connect(name: &str) -> File {
        for _ in 0..200 {
            match std::fs::OpenOptions::new().access_mode(0x12008b).open(name) {
                Err(busy) if busy.raw_os_error() == Some(231) => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                other => return other.unwrap(),
            }
        }
        panic!("{name} never took a client");
    }

    /// Serves one client on `pipe` and returns what that client was told about "rep".
    fn served(pipe: &mut Pipe, indexes: &[RwLock<Index>], name: &str) -> Value {
        std::thread::scope(|scope| {
            let server = scope.spawn(|| pipe.serve_one(indexes));
            let mut client = connect(name);
            client.write_all(&ask("rep", 10)).unwrap();
            let mut len = [0u8; 4];
            client.read_exact(&mut len).unwrap();
            let mut body = vec![0u8; u32::from_le_bytes(len) as usize];
            client.read_exact(&mut body).unwrap();
            drop(client);
            server.join().unwrap().unwrap();
            serde_json::from_slice(&body).unwrap()
        })
    }

    #[test]
    fn a_client_gets_an_answer_over_the_real_pipe() {
        let name = test_pipe("answer");
        let mut pipe = Pipe::create(&name).unwrap();
        let indexes = index(&["report.txt"]);

        let reply = served(&mut pipe, &indexes, &name);

        assert_eq!(reply["hits"][0]["path"], r"C:\report.txt");
    }

    #[test]
    fn a_client_that_left_before_being_served_does_not_wedge_the_pipe() {
        let name = test_pipe("left");
        let mut pipe = Pipe::create(&name).unwrap();
        let indexes = index(&["report.txt"]);
        drop(connect(&name));
        let _ = pipe.serve_one(&indexes);

        let reply = served(&mut pipe, &indexes, &name);

        assert_eq!(reply["hits"][0]["path"], r"C:\report.txt");
    }

    #[test]
    fn a_name_someone_else_holds_is_not_joined() {
        // A squatter that would welcome further instances: any number, no access list.
        let name = test_pipe("squatted");
        // SAFETY: the name is NUL-terminated; the handle is owned by the `File`.
        let _squatter = unsafe {
            let handle = CreateNamedPipeW(
                wide(&name).as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE,
                255, // PIPE_UNLIMITED_INSTANCES
                1 << 16,
                1 << 16,
                0,
                std::ptr::null(),
            );
            assert_ne!(handle, INVALID_HANDLE_VALUE);
            File::from_raw_handle(handle)
        };

        assert!(Pipe::create(&name).is_err());
    }

    #[test]
    fn a_second_server_on_the_same_name_is_refused() {
        let name = test_pipe("second");
        let _first = Pipe::create(&name).unwrap();

        assert!(Pipe::create(&name).is_err());
    }

    #[test]
    fn a_client_may_not_ask_for_more_than_reading_and_writing_data() {
        let name = test_pipe("rights");
        let _pipe = Pipe::create(&name).unwrap();

        // Generic write includes the right to create another pipe instance.
        let greedy = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&name);

        assert_eq!(greedy.unwrap_err().kind(), ErrorKind::PermissionDenied);
    }

    #[test]
    fn answers_a_query_with_matching_hits() {
        let indexes = index(&["report.txt", "other.txt"]);

        let (got, _) = replies([ask("rep", 10), ask("OTHER", 10)].concat(), &indexes);

        assert_eq!(
            got,
            [
                json!({ "hits": [{ "path": r"C:\report.txt", "isDir": false }], "truncated": false }),
                json!({ "hits": [{ "path": r"C:\other.txt", "isDir": false }], "truncated": false }),
            ]
        );
    }

    #[test]
    fn clamps_the_limit() {
        let names: Vec<String> = (0..1200).map(|i| format!("match-{i}")).collect();
        let indexes = index(&names.iter().map(String::as_str).collect::<Vec<_>>());

        let (got, _) = replies(ask("match", 1_000_000), &indexes);

        assert_eq!(got[0]["hits"].as_array().unwrap().len(), 1000);
        assert_eq!(got[0]["truncated"], true);
    }

    #[test]
    fn refuses_a_frame_over_the_size_cap() {
        let mut sent = (1u32 << 20).to_le_bytes().to_vec();
        sent.extend(ask("rep", 10)); // must not be read as a body, or as a next frame

        let (got, read) = replies(sent, &index(&["report.txt"]));

        assert_eq!(got.len(), 1);
        assert!(got[0]["error"].is_string());
        assert_eq!(read, 4);
    }

    #[test]
    fn refuses_a_request_that_is_not_a_query() {
        let bad: [&[u8]; 5] = [
            br#"{"query": "rep", "limit": 10, "open": "C:\\x"}"#,
            br#"{"query": "rep", "limit": "10"}"#,
            br#"{"query": "rep"}"#,
            br#"["rep", 10]"#,
            b"{\"query\": \"\xFF\", \"limit\": 1}",
        ];
        for body in bad {
            let sent = [frame(body), ask("rep", 10)].concat();

            let (got, _) = replies(sent, &index(&["report.txt"]));

            assert_eq!(got.len(), 1, "kept talking after {body:?}");
            assert!(got[0]["error"].is_string(), "answered {body:?}");
        }
    }

    #[test]
    fn ends_quietly_when_the_client_hangs_up() {
        let whole = ask("rep", 10);
        for cut in [0, 2, 4, whole.len() - 1] {
            let (got, _) = replies(whole[..cut].to_vec(), &index(&["report.txt"]));

            assert_eq!(got, [] as [Value; 0]);
        }
        // Positive control: the uncut frame is answered.
        assert_eq!(replies(whole, &index(&["report.txt"])).0.len(), 1);
    }
}
