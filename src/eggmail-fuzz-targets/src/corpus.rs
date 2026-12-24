use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorpusFile {
    pub name: String,
    pub content: Vec<u8>,
}

pub fn seeds(target: &str) -> Vec<CorpusFile> {
    files_in(fuzz_folder().join("corpus").join(target))
}

pub fn regressions(target: &str) -> Vec<CorpusFile> {
    files_in(fuzz_folder().join("regressions").join(target))
}

pub(crate) fn fuzz_folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fuzz")
}

fn files_in(folder: PathBuf) -> Vec<CorpusFile> {
    if !folder.exists() {
        return Vec::new();
    }

    let mut files: Vec<CorpusFile> = fs::read_dir(folder)
        .expect("a readable folder")
        .map(|entry| {
            let path = entry.expect("a readable folder entry").path();
            let name = path.file_name().expect("a file name").to_string_lossy().into_owned();
            CorpusFile { name, content: fs::read(path).expect("a readable file") }
        })
        .collect();
    files.sort_by(|first, second| first.name.cmp(&second.name));
    files
}
