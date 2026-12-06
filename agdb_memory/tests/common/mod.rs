pub const TMP: &str = env!("CARGO_TARGET_TMPDIR");

// Removes the database file, its write ahead log and lock file when dropped.
pub struct TestFile {
    pub path: String,
    name: String,
}

impl TestFile {
    pub fn new(name: &str) -> Self {
        let file = Self {
            path: format!("{TMP}/{name}"),
            name: name.to_string(),
        };
        file.remove();
        file
    }

    fn remove(&self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(format!("{TMP}/.{}", self.name));
        let _ = std::fs::remove_file(format!("{}.lock", self.path));
    }
}

impl Drop for TestFile {
    fn drop(&mut self) {
        self.remove();
    }
}
