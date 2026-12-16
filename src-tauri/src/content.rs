//! Whole files for the page's previews, served through the `content` URI
//! scheme.

use std::io::Read;
use std::path::{Path, PathBuf};

/// The largest file served: each is read into memory whole.
const LARGEST: u64 = 200 * 1024 * 1024;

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
        _ => return None,
    };
    Some((file.to_path_buf(), kind))
}

/// The file's bytes. Refused where reading would download it. The file is
/// not held: others may rename or delete it, even meanwhile.
pub fn read(file: &Path) -> std::io::Result<Vec<u8>> {
    let meta = std::fs::metadata(file)?;
    if !meta.is_file() || crate::listing::online(&meta) || meta.len() > LARGEST {
        return Err(std::io::Error::other("Not a file that can be previewed"));
    }
    // Never more than that, though another program is still writing to it.
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(file)?.take(LARGEST).read_to_end(&mut bytes)?;
    Ok(bytes)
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
    fn anything_but_a_full_plain_path_to_a_listed_type_is_refused() {
        for path in [
            "a.png",
            "C:a.png",
            "C:\\a\\..\\b.png",
            "\\\\?\\C:\\a.png",
            "\\\\.\\C:\\a.png",
            "C:\\a.html",
            "C:\\a.svg",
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

        assert_eq!(read(&file).unwrap(), b"picture");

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

        assert!(read(&inner).is_err());
        assert!(read(&folder.join("missing.png")).is_err());
        assert!(read(&large).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_kept_online_only_is_not_read() {
        let folder = temp("content-online");
        let file = folder.join("cloud.png");
        std::fs::write(&file, b"picture").unwrap();
        mark(&file, "+o");

        assert!(read(&file).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
