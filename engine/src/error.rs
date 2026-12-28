use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn err<T>(code: &'static str, message: impl Into<String>) -> Result<T> {
    Err(Error { code, message: message.into() })
}

impl Error {
    pub fn json(&self) -> Value {
        json!({"code": self.code, "message": self.message})
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        let code = match e.kind() {
            std::io::ErrorKind::NotFound => "not_found",
            std::io::ErrorKind::PermissionDenied => "no_permission",
            std::io::ErrorKind::StorageFull => "disk_full",
            _ => "io",
        };
        Error { code, message: e.to_string() }
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error { code: "bad_json", message: e.to_string() }
    }
}
