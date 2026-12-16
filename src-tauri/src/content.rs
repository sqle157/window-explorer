//! Whole files for the page's previews, served through the `content` URI
//! scheme.

use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};
use tauri::http::Response;

/// The largest file answered whole: it is all in memory at once.
const LARGEST: u64 = 200 * 1024 * 1024;

/// The largest piece of a file answered at once: a player asks on from there.
const PIECE: u64 = 4 * 1024 * 1024;

/// The file an address of the `content` scheme asks for and its content type:
/// `content://localhost/?path=…`. None unless the path is a full, plain one
/// and its type is listed here. Nothing that can run a script may be added:
/// the page would run it as its own. Other parts of the address are ignored.
pub fn asked(address: &str) -> Option<(PathBuf, &'static str)> {
    let address = tauri::Url::parse(address).ok()?;
    let (_, path) = address.query_pairs().find(|(key, _)| key == "path")?;
    let file = crate::fileops::ordinary(&path)?;
    // A colon in the name leads to a second stream inside the file, and the
    // type after it is not the file's.
    if file.file_name()?.to_str()?.contains(':') {
        return None;
    }
    let kind = match file.extension()?.to_str()?.to_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "ogg" | "opus" => "audio/ogg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        // Opened by the webview's own viewer, in a frame of another origin.
        "pdf" => "application/pdf",
        _ => return None,
    };
    Some((file.to_path_buf(), kind))
}

/// The bytes of an answer.
#[derive(Debug, PartialEq)]
enum Found {
    Whole(Vec<u8>),
    /// Those from `from` on, in a file of `len` bytes.
    Piece { bytes: Vec<u8>, from: u64, len: u64 },
    /// None: the range starts past the end of a file of `len` bytes.
    Past { len: u64 },
}

/// The bytes a `Range` header asks for in a file of `len`; empty if it starts
/// past the end. None for one to be ignored, as HTTP has it: not of this form,
/// or several ranges at once.
fn span(range: &str, len: u64) -> Option<Range<u64>> {
    Some(match range.strip_prefix("bytes=")?.split_once('-')? {
        ("", last) => len.saturating_sub(last.parse().ok()?)..len,
        (from, "") => from.parse().ok()?..len,
        (from, to) => {
            let (from, to): (u64, u64) = (from.parse().ok()?, to.parse().ok()?);
            if to < from {
                return None;
            }
            from..to.saturating_add(1).min(len)
        }
    })
}

/// The file's bytes, or at most `PIECE` of the ones `range` asks for. Refused
/// where reading would download it. The file is not held: others may rename
/// or delete it, even meanwhile.
fn read(file: &Path, range: Option<&str>) -> std::io::Result<Found> {
    let meta = std::fs::metadata(file)?;
    let len = meta.len();
    let asked = range.and_then(|range| span(range, len));
    if !meta.is_file() || crate::listing::online(&meta) || (asked.is_none() && len > LARGEST) {
        return Err(std::io::Error::other("Not a file that can be previewed"));
    }
    let Range { start, end } = asked.clone().unwrap_or(0..len);
    let want = end.saturating_sub(start).min(if asked.is_some() { PIECE } else { LARGEST });
    let mut bytes = Vec::new();
    if want > 0 {
        let mut open = std::fs::File::open(file)?;
        open.seek(SeekFrom::Start(start))?;
        // Never more than that, though another program is still writing to it.
        bytes.reserve_exact(want as usize);
        open.take(want).read_to_end(&mut bytes)?;
    }
    Ok(match asked {
        None => Found::Whole(bytes),
        Some(_) if bytes.is_empty() => Found::Past { len },
        Some(_) => Found::Piece { bytes, from: start, len },
    })
}

/// What an address of the `content` scheme is answered with, given the
/// request's `Range`. A frame shows the text of a failure as it is; a picture
/// or a player only fails.
pub fn answer(address: &str, range: Option<&str>) -> Response<Vec<u8>> {
    let Some((file, kind)) = asked(address) else {
        return reply(400, "text/plain", None, Vec::new());
    };
    match read(&file, range) {
        Ok(Found::Whole(bytes)) => reply(200, kind, None, bytes),
        Ok(Found::Piece { bytes, from, len }) => {
            let last = from + bytes.len() as u64 - 1;
            reply(206, kind, Some(format!("bytes {from}-{last}/{len}")), bytes)
        }
        Ok(Found::Past { len }) => reply(416, kind, Some(format!("bytes */{len}")), Vec::new()),
        Err(_) => reply(404, "text/plain", None, b"This file cannot be shown.".to_vec()),
    }
}

fn reply(status: u16, kind: &str, range: Option<String>, body: Vec<u8>) -> Response<Vec<u8>> {
    let mut reply = Response::builder()
        .status(status)
        .header("Content-Type", kind)
        // Shown as the type it is listed as, whatever is in it.
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .header("Accept-Ranges", "bytes");
    if let Some(range) = range {
        reply = reply.header("Content-Range", range);
    }
    reply.body(body).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::tests::{mark, temp};

    fn address(path: &str) -> String {
        let mut address = tauri::Url::parse("http://content.localhost/").unwrap();
        address.query_pairs_mut().append_pair("path", path);
        address.to_string()
    }

    #[test]
    fn an_address_names_a_picture_and_its_type() {
        assert_eq!(
            asked(&address("C:\\My photos\\é & b.PNG")),
            Some((PathBuf::from("C:\\My photos\\é & b.PNG"), "image/png"))
        );
        assert_eq!(asked(&address("\\\\nas\\share\\a.jpg")).unwrap().1, "image/jpeg");
    }

    #[test]
    fn video_sound_and_pdf_have_their_types() {
        for (name, kind) in [
            ("a.mp4", "video/mp4"),
            ("a.M4V", "video/mp4"),
            ("a.mov", "video/quicktime"),
            ("a.mkv", "video/x-matroska"),
            ("a.webm", "video/webm"),
            ("a.mp3", "audio/mpeg"),
            ("a.wav", "audio/wav"),
            ("a.flac", "audio/flac"),
            ("a.ogg", "audio/ogg"),
            ("a.opus", "audio/ogg"),
            ("a.m4a", "audio/mp4"),
            ("a.aac", "audio/aac"),
            ("a.pdf", "application/pdf"),
        ] {
            let path = format!("C:\\{name}");
            assert_eq!(asked(&address(&path)), Some((PathBuf::from(&path), kind)));
        }
    }

    /// The status, the `Content-Range` and the body for `content` in a file,
    /// asked for with `range`.
    fn ranged(test: &str, content: &[u8], range: Option<&str>) -> (u16, Option<String>, Vec<u8>) {
        let folder = temp(test);
        let file = folder.join("a.mp4");
        std::fs::write(&file, content).unwrap();
        let got = answer(&address(&file.to_string_lossy()), range);
        std::fs::remove_dir_all(folder).unwrap();
        let named = got.headers().get("Content-Range").map(|v| v.to_str().unwrap().to_string());
        (got.status().as_u16(), named, got.into_body())
    }

    #[test]
    fn a_range_is_answered_with_those_bytes() {
        for (range, named, body) in [
            ("bytes=2-4", "bytes 2-4/8", "cde"),
            ("bytes=2-", "bytes 2-7/8", "cdefgh"),
            ("bytes=-3", "bytes 5-7/8", "fgh"),
            ("bytes=-99", "bytes 0-7/8", "abcdefgh"),
            ("bytes=6-99", "bytes 6-7/8", "gh"),
            ("bytes=0-0", "bytes 0-0/8", "a"),
        ] {
            let got = ranged("content-range", b"abcdefgh", Some(range));
            assert_eq!(got, (206, Some(named.to_string()), body.into()), "{range}");
        }
    }

    #[test]
    fn a_range_past_the_end_is_refused_with_the_length() {
        for range in ["bytes=8-", "bytes=8-9", "bytes=-0", "bytes=18446744073709551615-"] {
            let got = ranged("content-past", b"abcdefgh", Some(range));
            assert_eq!(got, (416, Some("bytes */8".to_string()), Vec::new()), "{range}");
        }
        let got = ranged("content-empty", b"", Some("bytes=0-"));
        assert_eq!(got, (416, Some("bytes */0".to_string()), Vec::new()));
    }

    #[test]
    fn without_a_range_that_makes_sense_the_file_is_answered_whole() {
        for range in [None, Some("bytes=4-2"), Some("bytes=0-1,3-4"), Some("bytes=a-b"), Some("lines=1-2"), Some("bytes=")] {
            let got = ranged("content-no-range", b"abcdefgh", range);
            assert_eq!(got, (200, None, b"abcdefgh".to_vec()), "{range:?}");
        }
    }

    #[test]
    fn a_large_file_is_answered_piece_by_piece_and_never_whole() {
        let folder = temp("content-pieces");
        let file = folder.join("a.mp4");
        let len = LARGEST + 10;
        let start = LARGEST - PIECE;
        {
            use std::io::Write;
            let mut made = std::fs::File::create(&file).unwrap();
            made.set_len(len).unwrap();
            made.seek(SeekFrom::Start(start)).unwrap();
            made.write_all(b"here").unwrap();
        }

        let address = address(&file.to_string_lossy());
        let piece = answer(&address, Some(&format!("bytes={start}-")));
        let whole = answer(&address, None);
        let several = answer(&address, Some("bytes=0-1,3-4"));
        std::fs::remove_dir_all(folder).unwrap();

        assert_eq!(several.status(), 404);
        assert_eq!(piece.status(), 206);
        assert_eq!(piece.headers()["Content-Range"], format!("bytes {start}-{}/{len}", start + PIECE - 1));
        assert_eq!(piece.body().len() as u64, PIECE);
        assert_eq!(&piece.body()[..5], b"here\0");
        assert_eq!(whole.status(), 404);
    }

    #[test]
    fn an_answer_is_shown_as_its_type_and_not_kept() {
        let folder = temp("content-headers");
        let file = folder.join("a.pdf");
        std::fs::write(&file, b"<html>").unwrap();
        let got = answer(&address(&file.to_string_lossy()), None);
        std::fs::remove_dir_all(folder).unwrap();

        assert_eq!(got.headers()["Content-Type"], "application/pdf");
        assert_eq!(got.headers()["X-Content-Type-Options"], "nosniff");
        assert_eq!(got.headers()["Cache-Control"], "no-store");
        assert_eq!(got.headers()["Accept-Ranges"], "bytes");
    }

    #[test]
    fn what_cannot_be_shown_says_so() {
        assert_eq!(answer(&address("C:\\a.html"), None).status(), 400);

        let missing = std::env::temp_dir().join("explorer-content-no-such-file.pdf");
        let got = answer(&address(&missing.to_string_lossy()), None);

        assert_eq!(got.status(), 404);
        assert_eq!(got.headers()["Content-Type"], "text/plain");
        assert_eq!(got.body(), b"This file cannot be shown.");
    }

    #[test]
    fn anything_but_a_full_plain_path_to_a_listed_type_is_refused() {
        for path in [
            "a.png",
            "C:a.png",
            "C:\\a\\..\\b.png",
            "\\\\?\\C:\\a.png",
            "\\\\.\\C:\\a.png",
            "C:\\a.html",
            "C:\\a.svg",
            "C:\\a.avi",
            "C:\\a.exe",
            "C:\\a",
            "C:\\a.png:page.html",
            "C:\\a.html:x.png",
            "\\\\nas\\share\\a.html:x.png",
            "",
        ] {
            assert_eq!(asked(&address(path)), None, "{path}");
        }
        assert_eq!(asked("http://content.localhost/"), None);
    }

    #[test]
    fn a_file_is_read_whole_and_not_held() {
        let folder = temp("content-whole");
        let (file, moved) = (folder.join("a.png"), folder.join("b.png"));
        std::fs::write(&file, b"picture").unwrap();

        assert_eq!(read(&file, None).unwrap(), Found::Whole(b"picture".to_vec()));

        std::fs::rename(&file, &moved).unwrap();
        std::fs::remove_file(&moved).unwrap();
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_folder_a_missing_file_and_one_too_large_are_errors() {
        let folder = temp("content-errors");
        let (inner, large) = (folder.join("x.png"), folder.join("large.png"));
        std::fs::create_dir(&inner).unwrap();
        // Only its length is set: nothing that size is written.
        std::fs::File::create(&large).unwrap().set_len(LARGEST + 1).unwrap();

        assert!(read(&inner, None).is_err());
        assert!(read(&folder.join("missing.png"), None).is_err());
        assert!(read(&large, None).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_kept_online_only_is_not_read() {
        let folder = temp("content-online");
        let file = folder.join("cloud.png");
        std::fs::write(&file, b"picture").unwrap();
        mark(&file, "+o");

        assert!(read(&file, None).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
