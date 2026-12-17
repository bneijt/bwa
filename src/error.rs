use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Usage,
    Config,
    ProgramNotFound,
}

#[derive(Debug)]
pub struct BwaError {
    kind: Kind,
    message: String,
}

pub type Result<T> = std::result::Result<T, BwaError>;

impl BwaError {
    pub fn usage(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Usage,
            message: message.into(),
        }
    }

    pub fn config(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Config,
            message: message.into(),
        }
    }

    pub fn program_not_found(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::ProgramNotFound,
            message: message.into(),
        }
    }

    pub fn exit_code(&self) -> i32 {
        match self.kind {
            Kind::Usage | Kind::Config => 2,
            Kind::ProgramNotFound => 127,
        }
    }
}

impl fmt::Display for BwaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BwaError {}
