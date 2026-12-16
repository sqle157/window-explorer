//! The pictures Windows gives files and folders, served to the page through
//! the `icon` URI scheme.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{E_NOTIMPL, SIZE};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, CreateBindCtx,
};
use windows::Win32::UI::Shell::{
    IFileSystemBindData, IFileSystemBindData_Impl, IShellItemImageFactory,
    SHCreateItemFromParsingName, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY, STR_FILE_SYS_BIND_DATA,
};
use windows::core::{HSTRING, Interface, implement};

/// The sizes served, in pixels: a row's icon and a grid cell's picture, and
/// each of them on a scaled display.
pub const SIZES: [u32; 5] = [16, 32, 48, 96, 192];

/// The path and size an address of the `icon` scheme asks for, and whether it
/// wants the file's thumbnail rather than its icon:
/// `icon://localhost/?path=…&size=…` with `&thumb=1` for a thumbnail. None
/// unless the path is a full, plain one and the size is one of `SIZES`: the
/// scheme serves nothing else. Other parts of the address are ignored.
///
/// With `type=txt` or `folder=1` instead of a path, the icon files of that
/// type, or folders, have: for an entry that is not on the disk. The path is
/// then `*.txt` or `*\`, which no file has.
pub fn asked(address: &str) -> Option<(String, u32, bool)> {
    let address = tauri::Url::parse(address).ok()?;
    let part = |name: &str| {
        let mut pairs = address.query_pairs();
        pairs
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let size = part("size")?
        .parse()
        .ok()
        .filter(|size| SIZES.contains(size))?;
    let path = match (part("folder"), part("type")) {
        (Some(_), _) => return Some((r"*\".into(), size, false)),
        (_, Some(kind)) => {
            let name = if kind.is_empty() { "x".into() } else { format!("x.{kind}") };
            crate::fileops::named(&name).ok().filter(|_| !kind.contains('.'))?;
            return Some((name.replacen('x', "*", 1), size, false));
        }
        _ => part("path")?,
    };
    crate::fileops::ordinary(&path)?;
    Some((path, size, part("thumb").as_deref() == Some("1")))
}

/// One picture's place: empty until it has been made.
type Place = Arc<Mutex<Option<Arc<Vec<u8>>>>>;

/// The pictures made so far, by path in small letters and size.
#[derive(Default)]
pub struct Icons(Mutex<HashMap<(String, u32), Place>>);

impl Icons {
    // ponytail: emptied when full rather than dropping the oldest; at 2,000
    // small pictures that is a megabyte or two, refilled as rows are drawn.
    // A place whose picture could not be made counts too.
    const KEPT: usize = 2000;

    /// The picture for `path` at `size`: the one made before, or `make`'s,
    /// which is then kept. One that cannot be made is asked for again.
    pub fn get(
        &self,
        path: &str,
        size: u32,
        make: impl FnOnce(&str, u32) -> Result<Vec<u8>, String>,
    ) -> Result<Arc<Vec<u8>>, String> {
        let key = (path.to_lowercase(), size);
        let place = {
            let mut places = self
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if places.len() >= Self::KEPT && !places.contains_key(&key) {
                places.clear();
            }
            places.entry(key).or_default().clone()
        };
        // Made under its own place's lock, not the lock on them all: a list
        // scrolled fast asks for one picture dozens of times at once and it
        // is made for the first only, while a file the shell is slow over (a
        // share that has gone away) holds up nobody else's.
        let mut kept = place
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(picture) = &*kept {
            return Ok(picture.clone());
        }
        let picture = Arc::new(make(path, size)?);
        *kept = Some(picture.clone());
        Ok(picture)
    }
}

/// A PNG of pixels as the shell gives them: rows from the top, each pixel
/// blue, green, red, alpha. An icon's colours are already multiplied by
/// alpha; a `thumbnail`'s are not (seen with a half see-through picture). A
/// thumbnail with no alpha anywhere is one of a format without transparency,
/// which comes with its alpha unset: it is written opaque.
pub fn png(width: u32, height: u32, shell: &[u8], thumbnail: bool) -> Result<Vec<u8>, String> {
    let opaque = thumbnail && shell.chunks_exact(4).all(|pixel| pixel[3] == 0);
    let pixels: Vec<u8> = shell
        .chunks_exact(4)
        .flat_map(|pixel| {
            if thumbnail {
                let alpha = if opaque { 255 } else { pixel[3] };
                return [pixel[2], pixel[1], pixel[0], alpha];
            }
            let alpha = pixel[3] as u32;
            // PNG keeps colour and alpha apart: divided back, rounded.
            let straight = |colour: u8| match alpha {
                0 => 0,
                _ => ((colour as u32 * 255 + alpha / 2) / alpha).min(255) as u8,
            };
            [
                straight(pixel[2]),
                straight(pixel[1]),
                straight(pixel[0]),
                pixel[3],
            ]
        })
        .collect();
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(&pixels)
        .map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(file)
}

/// A file of the type `kind` (`.txt`), or a folder if that is `\`, that the
/// shell takes to be there without looking.
fn made_up<T: Interface>(kind: &str) -> windows::core::Result<T> {
    #[implement(IFileSystemBindData)]
    struct Told(WIN32_FIND_DATAW);
    impl IFileSystemBindData_Impl for Told_Impl {
        fn SetFindData(&self, _: *const WIN32_FIND_DATAW) -> windows::core::Result<()> {
            Err(E_NOTIMPL.into())
        }
        fn GetFindData(&self, found: *mut WIN32_FIND_DATAW) -> windows::core::Result<()> {
            // SAFETY: the shell passes a place for it.
            unsafe { *found = self.0 };
            Ok(())
        }
    }
    let attributes = if kind == r"\" { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
    let told: IFileSystemBindData =
        Told(WIN32_FIND_DATAW { dwFileAttributes: attributes.0, ..Default::default() }).into();
    let path = format!(r"C:\x{}", kind.trim_end_matches('\\'));
    // SAFETY: plain COM calls; every pointer passed outlives its call.
    unsafe {
        let context = CreateBindCtx(0)?;
        context.RegisterObjectParam(STR_FILE_SYS_BIND_DATA, &told)?;
        SHCreateItemFromParsingName(&HSTRING::from(path), &context)
    }
}

/// The picture Windows shows for the file or folder at `path`, as a PNG: its
/// icon, `size` pixels square, or with `thumbnail` a picture of what is in
/// it, fitted within `size` pixels, and the icon where Windows has none.
/// Asks the shell, which may read the file and, for a thumbnail, runs the
/// handler Windows has for its type: call it off the main thread. A `path`
/// with `*` for a name is a type's, as `asked` gives it.
pub fn shell(path: &str, size: u32, thumbnail: bool) -> Result<Vec<u8>, String> {
    // SAFETY: balanced by the `CoUninitialize` below when it succeeded. A
    // thread already set up another way is used as it is.
    let ours = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    // In a closure so every COM object is released before COM is.
    let picture = (|| unsafe {
        let item: IShellItemImageFactory = match path.strip_prefix('*') {
            None => SHCreateItemFromParsingName(&HSTRING::from(path), None),
            Some(kind) => made_up(kind),
        }
        .map_err(|e| e.message())?;
        let side = size as i32;
        let image = |which| item.GetImage(SIZE { cx: side, cy: side }, which);
        // Asked for apart, not as "whichever there is": the two come with
        // their colours in different forms, and `png` must know which.
        let thumbnail = thumbnail
            .then(|| image(SIIGBF_THUMBNAILONLY).ok())
            .flatten();
        let (bitmap, thumbnail) = match thumbnail {
            Some(bitmap) => (bitmap, true),
            None => (image(SIIGBF_ICONONLY).map_err(|e| e.message())?, false),
        };
        // SAFETY: `bitmap` is ours until the `DeleteObject` below; the
        // buffers handed to GDI are as large as the sizes given with them.
        let mut shape = BITMAP::default();
        let read = GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some(&mut shape as *mut BITMAP as *mut _),
        );
        let (width, height) = (shape.bmWidth, shape.bmHeight);
        let mut pixels = vec![0u8; (width.max(0) as usize) * (height.max(0) as usize) * 4];
        let mut wanted = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: rows from the top.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let screen = CreateCompatibleDC(None);
        let rows = match read > 0 && !pixels.is_empty() {
            true => GetDIBits(
                screen,
                bitmap,
                0,
                height as u32,
                Some(pixels.as_mut_ptr() as *mut _),
                &mut wanted,
                DIB_RGB_COLORS,
            ),
            false => 0,
        };
        let _ = DeleteDC(screen);
        let _ = DeleteObject(bitmap.into());
        if rows != height || rows == 0 {
            return Err(format!("The icon could not be read: {path}"));
        }
        png(width as u32, height as u32, &pixels, thumbnail)
    })();
    if ours {
        // SAFETY: pairs with the successful `CoInitializeEx` above.
        unsafe { CoUninitialize() };
    }
    picture
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// The size and RGBA pixels of a PNG.
    fn decoded(png: &[u8]) -> (u32, u32, Vec<u8>) {
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let (width, height) = (reader.info().width, reader.info().height);
        let mut pixels = vec![0; (width * height * 4) as usize];
        reader.next_frame(&mut pixels).unwrap();
        (width, height, pixels)
    }

    #[test]
    fn pixels_become_a_png_with_their_colours_and_transparency() {
        // As the shell gives them: blue, green, red, alpha, colour already
        // multiplied by alpha. Red; half-transparent red; clear; white.
        let shell = [
            [0, 0, 255, 255],
            [0, 0, 128, 128],
            [0, 0, 0, 0],
            [255, 255, 255, 255],
        ]
        .concat();

        let (width, height, pixels) = decoded(&png(2, 2, &shell, false).unwrap());

        assert_eq!((width, height), (2, 2));
        let straight = [
            [255, 0, 0, 255],
            [255, 0, 0, 128],
            [0, 0, 0, 0],
            [255, 255, 255, 255],
        ]
        .concat();
        assert_eq!(pixels, straight);
    }

    #[test]
    fn an_address_names_a_path_and_a_size() {
        let address = "icon://localhost/?path=C%3A%5CUsers%5Cme%5Ca%20b.txt&size=16";

        assert_eq!(
            asked(address),
            Some(("C:\\Users\\me\\a b.txt".into(), 16, false))
        );
        // The form the webview on Windows uses for the same scheme.
        let http = "http://icon.localhost/?path=D%3A%5CPhim%20%E1%BA%A3nh&size=32";
        assert_eq!(asked(http), Some(("D:\\Phim ảnh".into(), 32, false)));
    }

    #[test]
    fn an_address_may_ask_for_the_sizes_the_grid_draws() {
        for size in [48, 96] {
            let address = format!("icon://localhost/?path=C%3A%5Ca.txt&size={size}");
            assert_eq!(asked(&address), Some(("C:\\a.txt".into(), size, false)));
        }
    }

    #[test]
    fn an_address_may_name_a_type_or_a_folder_instead_of_a_path() {
        let asked = |what: &str| asked(&format!("http://icon.localhost/?{what}&size=16"));

        assert_eq!(asked("type=txt"), Some(("*.txt".into(), 16, false)));
        assert_eq!(asked("type="), Some(("*".into(), 16, false)));
        assert_eq!(asked("folder=1"), Some(("*\\".into(), 16, false)));
        // Never a thumbnail: there is nothing in it.
        assert_eq!(asked("type=jpg&thumb=1"), Some(("*.jpg".into(), 16, false)));
        for kind in ["a%5Cb", "%2F", "x%3Ay", "..", "txt.", "a%22", "a%00"] {
            assert_eq!(asked(&format!("type={kind}")), None, "{kind}");
        }
    }

    #[test]
    fn a_type_has_the_icon_of_its_files_and_a_folder_its_own() {
        let dir = crate::listing::tests::temp("icon-types");
        std::fs::write(dir.join("a.txt"), "").unwrap();
        std::fs::write(dir.join("b.html"), "").unwrap();
        std::fs::create_dir(dir.join("c")).unwrap();
        let of = |name: &str| shell(dir.join(name).to_str().unwrap(), 48, false).unwrap();

        assert_eq!(shell("*.txt", 48, false).unwrap(), of("a.txt"));
        assert_eq!(shell("*.html", 48, false).unwrap(), of("b.html"));
        assert_eq!(shell("*\\", 48, false).unwrap(), of("c"));
        assert_ne!(of("a.txt"), of("b.html"));
        assert!(shell("*", 48, false).is_ok());
    }

    #[test]
    fn an_address_whose_path_is_not_absolute_is_refused() {
        for path in [
            "notes.txt",
            "..%5Cx",
            "C%3A%5CWindows%5C..",
            "ms-settings%3Adisplay",
            "",
        ] {
            assert_eq!(
                asked(&format!("icon://localhost/?path={path}&size=16")),
                None,
                "{path}"
            );
        }
        assert_eq!(asked("icon://localhost/?size=16"), None);
    }

    #[test]
    fn an_address_with_a_size_not_served_is_refused() {
        for size in ["17", "4096", "big", "", "-16"] {
            assert_eq!(
                asked(&format!("icon://localhost/?path=C%3A%5Ca.txt&size={size}")),
                None,
                "{size}"
            );
        }
        assert_eq!(asked("icon://localhost/?path=C%3A%5Ca.txt"), None);
    }

    #[test]
    fn the_same_picture_is_made_once() {
        let (icons, made) = (Icons::default(), Cell::new(0));
        let make = |path: &str, size: u32| {
            made.set(made.get() + 1);
            Ok(format!("{path} at {size}").into_bytes())
        };

        let first = icons.get("C:\\Users\\me\\a.txt", 16, make).unwrap();
        let again = icons.get("c:\\users\\ME\\A.TXT", 16, make).unwrap();

        assert_eq!(made.get(), 1);
        assert_eq!(first, again);
        icons.get("C:\\Users\\me\\a.txt", 32, make).unwrap();
        assert_eq!(made.get(), 2);
    }

    #[test]
    fn an_address_may_ask_for_a_thumbnail() {
        let plain = "icon://localhost/?path=C%3A%5Ca.jpg&size=192";
        assert_eq!(asked(plain), Some(("C:\\a.jpg".into(), 192, false)));

        // `v` only makes a changed file a new address.
        let thumb = "http://icon.localhost/?path=C%3A%5Ca.jpg&size=96&thumb=1&v=1700000000";
        assert_eq!(asked(thumb), Some(("C:\\a.jpg".into(), 96, true)));

        let other = "icon://localhost/?path=C%3A%5Ca.jpg&size=96&thumb=0";
        assert_eq!(asked(other), Some(("C:\\a.jpg".into(), 96, false)));
    }

    #[test]
    fn a_thumbnail_with_no_alpha_at_all_is_opaque() {
        // From a format without transparency: colour, alpha unset.
        let shell = [[0, 0, 255, 0], [10, 20, 30, 0]].concat();

        let (_, _, pixels) = decoded(&png(2, 1, &shell, true).unwrap());

        assert_eq!(pixels, [[255, 0, 0, 255], [30, 20, 10, 255]].concat());
        // A black picture is a picture too: a frame of a film, say.
        let (_, _, black) = decoded(&png(2, 1, &[0; 8], true).unwrap());
        assert_eq!(black, [[0, 0, 0, 255], [0, 0, 0, 255]].concat());
        // Its colours are as they come, not divided by alpha as an icon's.
        let (_, _, glass) = decoded(&png(1, 1, &[0, 0, 100, 128], true).unwrap());
        assert_eq!(glass, [100, 0, 0, 128]);
        // An icon with nothing drawn stays clear.
        let (_, _, clear) = decoded(&png(2, 1, &[0; 8], false).unwrap());
        assert_eq!(clear, [0; 8]);
    }

    /// A file in a folder of its own in the temp folder: tests run side by
    /// side, and each removes its folder when it is done.
    fn scratch(name: &str, content: &[u8]) -> std::path::PathBuf {
        let folder =
            std::env::temp_dir().join(format!("explorer-thumbs-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(name);
        std::fs::write(&file, content).unwrap();
        file
    }

    #[test]
    fn the_shell_gives_a_picture_file_its_thumbnail() {
        // Red all over, twice as wide as tall.
        let red = png(200, 100, &[0, 0, 255, 255].repeat(200 * 100), false).unwrap();
        let file = scratch("red.png", &red);

        let (width, height, pixels) = decoded(&shell(&file.to_string_lossy(), 96, true).unwrap());

        assert!(width > height && width <= 96, "{width} x {height}");
        let middle = ((height / 2 * width + width / 2) * 4) as usize;
        assert_eq!(pixels[middle..middle + 4], [255, 0, 0, 255]);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_file_without_a_thumbnail_gets_its_icon_instead() {
        let file = scratch("plain.txt", b"words");

        let (width, height, pixels) = decoded(&shell(&file.to_string_lossy(), 96, true).unwrap());

        assert!(width > 0 && height > 0);
        assert!(pixels.chunks(4).any(|pixel| pixel[3] > 0));
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_see_through_picture_keeps_its_colour_in_its_thumbnail() {
        // Dark red, half see-through, all over; as the shell would give it.
        let glass = png(96, 96, &[0, 0, 50, 128].repeat(96 * 96), false).unwrap();
        let file = scratch("glass.png", &glass);

        let (width, height, pixels) = decoded(&shell(&file.to_string_lossy(), 96, true).unwrap());

        let middle = ((height / 2 * width + width / 2) * 4) as usize;
        let [red, green, blue, alpha] = pixels[middle..middle + 4] else {
            panic!()
        };
        assert!(
            red.abs_diff(100) <= 3 && green == 0 && blue == 0 && alpha.abs_diff(128) <= 3,
            "{:?}",
            &pixels[middle..middle + 4]
        );
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_file_that_is_not_there_has_no_thumbnail() {
        let missing = std::env::temp_dir().join("explorer-icons-no-such-file.png");

        assert!(shell(&missing.to_string_lossy(), 96, true).is_err());
    }

    #[test]
    fn a_picture_asked_for_many_times_at_once_is_made_once() {
        let (icons, made) = (Icons::default(), std::sync::atomic::AtomicUsize::new(0));

        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    icons.get("C:\\a.txt", 16, |_, _| {
                        made.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        Ok(vec![1])
                    })
                });
            }
        });

        assert_eq!(made.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn a_slow_picture_does_not_hold_up_another() {
        use std::sync::mpsc::channel;
        let icons = &Icons::default();
        icons.get("C:\\b.txt", 16, |_, _| Ok(vec![2])).unwrap();
        let (started, slow_started) = channel();
        let (release, released) = channel::<()>();
        let (done, other) = channel();

        std::thread::scope(|scope| {
            // As a folder on a share that has gone away: the shell does not answer.
            scope.spawn(move || {
                icons.get("Z:\\a.txt", 16, |_, _| {
                    started.send(()).unwrap();
                    released.recv().unwrap();
                    Ok(vec![1])
                })
            });
            slow_started.recv().unwrap();
            scope.spawn(move || done.send(icons.get("C:\\b.txt", 16, |_, _| Ok(vec![9]))));
            let answered = other.recv_timeout(std::time::Duration::from_secs(2));
            release.send(()).unwrap();

            assert_eq!(answered.unwrap().unwrap().as_slice(), [2]);
        });
    }

    #[test]
    fn a_picture_that_cannot_be_made_is_asked_for_again() {
        let icons = Icons::default();

        let failed = icons.get("C:\\a.txt", 16, |_, _| Err("not there".into()));
        let then = icons.get("C:\\a.txt", 16, |_, _| Ok(vec![1, 2, 3]));

        assert_eq!(failed, Err("not there".to_string()));
        assert_eq!(then.unwrap().as_slice(), [1, 2, 3]);
    }

    #[test]
    fn the_shell_gives_this_program_an_icon() {
        let program = std::env::current_exe().unwrap();

        for size in SIZES {
            let (width, height, pixels) =
                decoded(&shell(&program.to_string_lossy(), size, false).unwrap());

            assert_eq!((width, height), (size, size));
            // Something to see: at least one pixel that is not clear.
            assert!(pixels.chunks(4).any(|pixel| pixel[3] > 0));
        }
    }

    #[test]
    fn a_file_that_is_not_there_has_no_icon() {
        let missing = std::env::temp_dir().join("explorer-icons-no-such-file.txt");

        assert!(shell(&missing.to_string_lossy(), 16, false).is_err());
    }
}
