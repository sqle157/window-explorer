//! The session file: the tabs and panes to bring back at the next start.

use serde::{Deserialize, Serialize};
use std::path::Path;
use std::{fs, io};

/// The format's version. A file of another one is not read: see `load`.
const VERSION: u32 = 1;

/// One pane: the folder of each tab, in order, and which tab is in front.
/// A tab with no folder opens the home folder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub tabs: Vec<Option<String>>,
    /// How each tab shows its entries: a list in the order of `tabs`, which
    /// the page gives and reads. Kept as it comes, whatever it is, so that
    /// views this build cannot read never cost the tabs; a file from before
    /// views has none.
    #[serde(default)]
    pub views: serde_json::Value,
    /// What each tab's entries are sorted by, kept in the same way.
    #[serde(default)]
    pub orders: serde_json::Value,
    pub front: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub split: bool,
    /// The pane that had the keyboard.
    pub active: u32,
    /// Whether hidden entries are listed. A file from before the
    /// choice has none: they are not.
    #[serde(default)]
    pub hidden: bool,
    /// Whether the preview pane is open. A file from before it has none: it is not.
    #[serde(default)]
    pub preview: bool,
    pub panes: Vec<Pane>,
}

/// The file as written: the session with the format's version beside it.
#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    #[serde(flatten)]
    session: Session,
}

/// The session in `file`. None if the file is missing, unreadable, not a
/// session, or of another version; it is left as it is, never repaired.
pub fn load(file: &Path) -> Option<Session> {
    let stored: Stored = serde_json::from_str(&fs::read_to_string(file).ok()?).ok()?;
    (stored.version == VERSION).then_some(stored.session)
}

/// Writes the session to `file`, making its folder if needed. Written beside
/// it and then renamed over it: a crash partway leaves the session before.
// ponytail: not flushed to disk before the rename, so a power cut right after
// a save can leave an empty file, which loads as no session. `sync_all`
// before the rename is the upgrade; it costs a disk flush on every change.
pub fn save(file: &Path, session: &Session) -> io::Result<()> {
    let stored = Stored { version: VERSION, session: session.clone() };
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let beside = file.with_extension("json.tmp");
    fs::write(&beside, serde_json::to_vec(&stored)?)?;
    fs::rename(&beside, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A fresh folder under the temp folder; the session file would go in it.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("explorer-session-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn two_panes() -> Session {
        Session {
            split: true,
            active: 1,
            hidden: true,
            preview: true,
            panes: vec![
                Pane {
                    tabs: vec![Some("C:\\Users".into()), None],
                    views: serde_json::json!(["grid", "details"]),
                    orders: serde_json::json!([{"by": "size", "down": true}, {"by": "name", "down": false}]),
                    front: 1,
                },
                Pane { tabs: vec![Some("D:\\Phim ảnh".into())], views: serde_json::json!(["details"]), orders: serde_json::json!([{"by": "modified", "down": false}]), front: 0 },
            ],
        }
    }

    #[test]
    fn a_saved_session_loads_back() {
        let file = scratch("round-trip").join("session.json");

        save(&file, &two_panes()).unwrap();

        assert_eq!(load(&file), Some(two_panes()));
    }

    #[test]
    fn a_session_saved_before_views_orders_and_the_preview_loads_with_none() {
        let file = scratch("before-views").join("session.json");
        let before = r#"{"version":1,"split":false,"active":0,"panes":[{"tabs":["C:\\Users",null],"front":1}]}"#;
        fs::write(&file, before).unwrap();

        let session = load(&file).unwrap();

        let pane = Pane { tabs: vec![Some("C:\\Users".into()), None], views: serde_json::Value::Null, orders: serde_json::Value::Null, front: 1 };
        assert_eq!(session, Session { split: false, active: 0, hidden: false, preview: false, panes: vec![pane] });
    }

    #[test]
    fn views_that_make_no_sense_do_not_cost_the_session() {
        for views in ["[7, \"grid\"]", "\"grid\"", "null", "{}"] {
            let file = scratch("odd-views").join("session.json");
            let odd = format!(
                r#"{{"version":1,"split":false,"active":0,"panes":[{{"tabs":["C:\\Users"],"views":{views},"front":0}}]}}"#
            );
            fs::write(&file, odd).unwrap();

            let session = load(&file).expect(views);

            assert_eq!(session.panes[0].tabs, [Some("C:\\Users".to_string())], "{views}");
        }
    }

    #[test]
    fn the_orders_are_kept_whatever_they_are() {
        // The last ones make no sense: the page's to judge, not a reason to lose the tabs.
        for orders in [r#"[{"by":"size","down":true}]"#, "[7]", "\"size\"", "{}"] {
            let file = scratch("orders").join("session.json");
            let before = format!(
                r#"{{"version":1,"split":false,"active":0,"panes":[{{"tabs":["C:\\Users"],"orders":{orders},"front":0}}]}}"#
            );
            fs::write(&file, before).unwrap();

            save(&file, &load(&file).expect(orders)).unwrap();

            let after = fs::read_to_string(&file).unwrap();
            assert!(after.contains(&format!(r#""orders":{orders}"#)), "{orders}: {after}");
        }
    }

    #[test]
    fn a_missing_file_is_no_session() {
        assert_eq!(load(&scratch("missing").join("session.json")), None);
    }

    #[test]
    fn a_damaged_file_is_no_session_and_is_left_alone() {
        let file = scratch("damaged").join("session.json");
        fs::write(&file, "{ \"version\": 1, \"panes\": [").unwrap();

        assert_eq!(load(&file), None);

        assert_eq!(fs::read_to_string(&file).unwrap(), "{ \"version\": 1, \"panes\": [");
    }

    #[test]
    fn another_version_is_no_session_and_is_left_alone() {
        let file = scratch("version").join("session.json");
        save(&file, &two_panes()).unwrap();
        let newer = fs::read_to_string(&file).unwrap().replace("\"version\":1", "\"version\":2");
        assert!(newer.contains("\"version\":2"));
        fs::write(&file, &newer).unwrap();

        assert_eq!(load(&file), None);

        assert_eq!(fs::read_to_string(&file).unwrap(), newer);
    }

    #[test]
    fn saving_replaces_the_session_before_and_leaves_no_other_file() {
        let dir = scratch("replace");
        let file = dir.join("session.json");
        save(&file, &two_panes()).unwrap();
        let one = Session { split: false, active: 0, hidden: false, preview: false, panes: vec![Pane { tabs: vec![None], views: serde_json::json!(["details"]), orders: serde_json::Value::Null, front: 0 }] };

        save(&file, &one).unwrap();

        assert_eq!(load(&file), Some(one));
        let names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["session.json"]);
    }

    #[test]
    fn saving_makes_the_folder_if_it_is_not_there() {
        let file = scratch("first-run").join("not-yet").join("session.json");

        save(&file, &two_panes()).unwrap();

        assert_eq!(load(&file), Some(two_panes()));
    }
}
