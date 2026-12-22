use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportOutcome {
    Completed {
        path: PathBuf,
        messages: u64,
        excluded: u64,
        media_files: u64,
    },
    Cancelled,
    Failed(String),
}
