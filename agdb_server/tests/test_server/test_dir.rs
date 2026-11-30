use super::TestServerImpl;
use super::platform;
use super::test_error::TestError;
use agplatform::Fs;
use agplatform::Platform;
use std::path::PathBuf;

pub struct TestDir {
    pub dir: PathBuf,
}

impl TestDir {
    pub fn new() -> Result<Self, TestError> {
        let dir = format!("static_files_test{}", TestServerImpl::next_port()?).into();
        platform().fs().create_dir_all(&dir)?;
        Ok(Self { dir })
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = platform().fs().remove_dir_all(&self.dir);
    }
}
