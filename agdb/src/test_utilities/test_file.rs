use std::io::ErrorKind;
use std::panic::Location;
use std::path::Path;
use std::time::Duration;

const REMOVE_ATTEMPTS: u32 = 5;
const REMOVE_RETRY_DELAY: Duration = Duration::from_millis(20);

pub struct TestFile {
    filename: String,
}

impl TestFile {
    pub fn file_name(&self) -> &String {
        &self.filename
    }

    #[track_caller]
    pub fn new() -> Self {
        let caller = Location::caller();
        let file = format!(
            "./{}.{}.{}.testfile",
            Path::new(caller.file())
                .file_name()
                .unwrap()
                .to_str()
                .unwrap(),
            caller.line(),
            caller.column()
        );

        TestFile::from(file)
    }

    pub fn hidden_filename(filename: &String) -> String {
        let path = Path::new(filename);
        let name: String = path.file_name().unwrap().to_str().unwrap().to_string();
        let parent = path.parent().unwrap();

        parent
            .join(Path::new(&(".".to_string() + &name)))
            .to_str()
            .unwrap()
            .to_string()
    }

    // WHY: on Windows a file that was just closed can still be locked for a moment.
    fn remove_file_if_exists(filename: &String) -> std::io::Result<()> {
        let mut attempt = 1;

        loop {
            match std::fs::remove_file(filename) {
                Ok(()) => return Ok(()),
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
                Err(error) if attempt == REMOVE_ATTEMPTS => return Err(error),
                Err(_) => std::thread::sleep(REMOVE_RETRY_DELAY),
            }

            attempt += 1;
        }
    }
}

impl Default for TestFile {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TestFile {
    fn drop(&mut self) {
        let _ = Self::remove_file_if_exists(&self.filename);
        let _ = Self::remove_file_if_exists(&Self::hidden_filename(&self.filename));
    }
}

impl From<&str> for TestFile {
    fn from(filename: &str) -> Self {
        TestFile::from(filename.to_string())
    }
}

impl From<String> for TestFile {
    fn from(filename: String) -> Self {
        Self::remove_file_if_exists(&filename).unwrap();
        Self::remove_file_if_exists(&Self::hidden_filename(&filename)).unwrap();

        TestFile { filename }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    fn touch(filename: &str) {
        File::create(filename).unwrap();
    }

    fn source_file_name() -> String {
        Path::new(file!())
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string()
    }

    mod test_file {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_name_file_after_caller_location() {
                let line = line!() + 1;
                let test_file = TestFile::new();

                let name = test_file.file_name();

                assert!(name.starts_with("./"));
                assert!(name.ends_with(".testfile"));
                assert!(name.contains(&format!("{}.{line}.", source_file_name())));
            }

            #[test]
            fn new_should_give_distinct_names_on_distinct_lines() {
                let first = TestFile::new();
                let second = TestFile::new();

                assert_ne!(first.file_name(), second.file_name());
            }

            #[test]
            fn new_should_remove_leftover_files() {
                let leftover = TestFile::new().file_name().clone();
                let hidden = TestFile::hidden_filename(&leftover);
                touch(&leftover);
                touch(&hidden);

                let _ = TestFile::from(leftover.clone());

                assert!(!Path::new(&leftover).exists());
                assert!(!Path::new(&hidden).exists());
            }
        }

        mod file_name {
            use super::*;

            #[test]
            fn file_name_should_return_name_it_was_created_with() {
                let filename = "./test_file-file_name_should_return_name";
                let test_file = TestFile::from(filename);

                assert_eq!(test_file.file_name(), filename);
            }
        }

        mod hidden_filename {
            use super::*;

            #[test]
            fn hidden_filename_should_prefix_name_with_dot_keeping_directory() {
                let hidden = TestFile::hidden_filename(&"./dir/name.ext".to_string());

                assert_eq!(Path::new(&hidden), Path::new("./dir").join(".name.ext"));
            }

            #[test]
            fn hidden_filename_without_directory_should_prefix_name() {
                assert_eq!(TestFile::hidden_filename(&"name".to_string()), ".name");
            }

            #[test]
            fn hidden_filename_of_hidden_name_should_add_another_dot() {
                assert_eq!(TestFile::hidden_filename(&".name".to_string()), "..name");
            }

            #[test]
            #[should_panic]
            fn hidden_filename_without_file_name_should_panic() {
                TestFile::hidden_filename(&"..".to_string());
            }
        }

        mod remove_file_if_exists {
            use super::*;

            #[test]
            fn remove_file_if_exists_should_remove_existing_file() {
                let filename = "./test_file-remove_file_if_exists_existing".to_string();
                touch(&filename);

                TestFile::remove_file_if_exists(&filename).unwrap();

                assert!(!Path::new(&filename).exists());
            }

            #[test]
            fn remove_file_if_exists_missing_file_should_succeed() {
                let filename = "./test_file-remove_file_if_exists_missing".to_string();

                TestFile::remove_file_if_exists(&filename).unwrap();
                TestFile::remove_file_if_exists(&filename).unwrap();
            }

            #[test]
            fn remove_file_if_exists_directory_should_fail_after_retries() {
                let dirname = "./test_file-remove_file_if_exists_directory".to_string();
                let _ = std::fs::remove_dir(&dirname);
                std::fs::create_dir(&dirname).unwrap();

                let result = TestFile::remove_file_if_exists(&dirname);

                std::fs::remove_dir(&dirname).unwrap();
                assert!(result.is_err());
            }
        }

        mod default {
            use super::*;

            #[allow(clippy::module_inception)]
            mod default {
                use super::*;

                #[test]
                fn default_should_name_file_after_caller_location() {
                    let line = line!() + 1;
                    let test_file = TestFile::default();

                    assert!(!test_file.file_name().is_empty());
                    assert!(
                        test_file
                            .file_name()
                            .contains(&format!("{}.{line}.", source_file_name()))
                    );
                }
            }
        }

        mod from {
            use super::*;

            #[allow(clippy::module_inception)]
            mod from {
                use super::*;

                #[test]
                fn from_str_should_keep_name() {
                    let test_file = TestFile::from("./test_file-from_str_should_keep_name");

                    assert_eq!(
                        test_file.file_name(),
                        "./test_file-from_str_should_keep_name"
                    );
                }

                #[test]
                fn from_string_should_keep_name() {
                    let filename = "./test_file-from_string_should_keep_name".to_string();

                    let test_file = TestFile::from(filename.clone());

                    assert_eq!(test_file.file_name(), &filename);
                }

                #[test]
                fn from_should_remove_existing_file() {
                    let filename = "./test_file-from_should_remove_existing_file";
                    touch(filename);

                    let _test_file = TestFile::from(filename);

                    assert!(!Path::new(filename).exists());
                }

                #[test]
                fn from_should_remove_existing_hidden_file() {
                    let filename = "./test_file-from_should_remove_existing_hidden_file";
                    let hidden = "./.test_file-from_should_remove_existing_hidden_file";
                    touch(filename);
                    touch(hidden);

                    let _test_file = TestFile::from(filename);

                    assert!(!Path::new(filename).exists());
                    assert!(!Path::new(hidden).exists());
                }

                #[test]
                fn from_missing_files_should_not_create_them() {
                    let filename = "./test_file-from_missing_files_should_not_create_them";

                    let _test_file = TestFile::from(filename);

                    assert!(!Path::new(filename).exists());
                    assert!(!Path::new(&TestFile::hidden_filename(&filename.to_string())).exists());
                }

                #[test]
                #[should_panic]
                fn from_unremovable_file_should_panic() {
                    let dirname = "./test_file-from_unremovable_file_should_panic";
                    let _ = std::fs::remove_dir(dirname);
                    std::fs::create_dir(dirname).unwrap();
                    let _cleanup = scopeguard(dirname);

                    let _ = TestFile::from(dirname);
                }
            }
        }

        mod drop {
            use super::*;

            #[allow(clippy::module_inception)]
            mod drop {
                use super::*;

                #[test]
                fn drop_should_remove_file() {
                    let filename = "./test_file-drop_should_remove_file";

                    {
                        let _test_file = TestFile::from(filename);
                        touch(filename);
                        assert!(Path::new(filename).exists());
                    }

                    assert!(!Path::new(filename).exists());
                }

                #[test]
                fn drop_should_remove_hidden_file() {
                    let filename = "./test_file-drop_should_remove_hidden_file";
                    let hidden = "./.test_file-drop_should_remove_hidden_file";

                    {
                        let _test_file = TestFile::from(filename);
                        touch(filename);
                        touch(hidden);
                    }

                    assert!(!Path::new(filename).exists());
                    assert!(!Path::new(hidden).exists());
                }

                #[test]
                fn drop_without_files_should_do_nothing() {
                    let _test_file = TestFile::from("./test_file-drop_without_files");
                }

                #[test]
                fn drop_should_not_panic_when_file_cannot_be_removed() {
                    let dirname = "./test_file-drop_unremovable";
                    let _ = std::fs::remove_dir(dirname);

                    {
                        let _test_file = TestFile::from(dirname);
                        std::fs::create_dir(dirname).unwrap();
                    }

                    assert!(Path::new(dirname).is_dir());
                    std::fs::remove_dir(dirname).unwrap();
                }
            }
        }
    }

    struct RemoveDir(&'static str);

    impl Drop for RemoveDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir(self.0);
        }
    }

    fn scopeguard(dirname: &'static str) -> RemoveDir {
        RemoveDir(dirname)
    }
}
