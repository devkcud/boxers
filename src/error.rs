use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "use 1–64 letters (ASCII), digits, underscores, dots or hyphens, starting with a letter, digit or underscore"
    )]
    Name,
    #[error("no such box: {0}")]
    Missing(String),
    #[error("box already exists: {0}")]
    Duplicate(String),
    #[error("unsupported schema version {0}, expected version 1")]
    Schema(i64),
    #[error("unsafe or reserved path: {0:?}")]
    Path(PathBuf),
    #[error("invalid or reserved environment key: {0}")]
    Environment(String),
    #[error("required program {0} missing from /usr/bin or /bin, run boxers doctor")]
    Program(String),
}
