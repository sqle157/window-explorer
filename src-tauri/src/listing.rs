use serde::Serialize;
use std::path::Path;

#[derive(Debug, Serialize, PartialEq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// Milliseconds since the Unix epoch.
    pub modified_ms: u64,
}

/// Entries of `dir`, folders first, then by name.
pub fn list_dir(_dir: &Path) -> std::io::Result<Vec<Entry>> {
    todo!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn lists_folders_first_then_files() {
        let dir = std::env::temp_dir().join(format!("explorer-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join("b.txt"), "bb").unwrap();

        let entries = list_dir(&dir);
        fs::remove_dir_all(&dir).unwrap();

        let got: Vec<(String, bool)> = entries
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.is_dir))
            .collect();
        assert_eq!(
            got,
            [
                ("sub".to_string(), true),
                ("a.txt".to_string(), false),
                ("b.txt".to_string(), false),
            ]
        );
    }
}
