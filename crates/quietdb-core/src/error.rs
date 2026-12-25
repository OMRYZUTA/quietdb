use serde::Serialize;

/// Every error the core can surface to the UI. The `kind` is stable and the
/// message is meant to be shown to the user verbatim.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Db(String),
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    ReadOnly(String),
    #[error("Query cancelled")]
    Cancelled,
    #[error("{0}")]
    Io(String),
    #[error("Keychain: {0}")]
    Keychain(String),
}

impl Error {
    pub fn kind(&self) -> &'static str {
        match self {
            Error::Db(_) => "db",
            Error::Invalid(_) => "invalid",
            Error::NotFound(_) => "not_found",
            Error::ReadOnly(_) => "read_only",
            Error::Cancelled => "cancelled",
            Error::Io(_) => "io",
            Error::Keychain(_) => "keychain",
        }
    }

    pub fn invalid(msg: impl Into<String>) -> Self {
        Error::Invalid(msg.into())
    }
}

impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut st = s.serialize_struct("Error", 2)?;
        st.serialize_field("kind", self.kind())?;
        st.serialize_field("message", &self.to_string())?;
        st.end()
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e.to_string())
    }
}

impl From<csv::Error> for Error {
    fn from(e: csv::Error) -> Self {
        Error::Io(e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Invalid(e.to_string())
    }
}

impl From<tokio_postgres::Error> for Error {
    fn from(e: tokio_postgres::Error) -> Self {
        if let Some(db) = e.as_db_error() {
            if db.code() == &tokio_postgres::error::SqlState::QUERY_CANCELED {
                return Error::Cancelled;
            }
            let mut msg = format!("{}: {}", db.severity(), db.message());
            if let Some(detail) = db.detail() {
                msg.push_str(&format!("\nDetail: {detail}"));
            }
            if let Some(hint) = db.hint() {
                msg.push_str(&format!("\nHint: {hint}"));
            }
            if let Some(tokio_postgres::error::ErrorPosition::Original(pos)) = db.position() {
                msg.push_str(&format!("\nPosition: {pos}"));
            }
            return Error::Db(msg);
        }
        // tokio-postgres hides the underlying cause behind a generic message.
        let mut msg = e.to_string();
        let mut src = std::error::Error::source(&e);
        while let Some(s) = src {
            msg.push_str(&format!(": {s}"));
            src = s.source();
        }
        Error::Db(msg)
    }
}

impl From<mysql_async::Error> for Error {
    fn from(e: mysql_async::Error) -> Self {
        if let mysql_async::Error::Server(ref se) = e {
            // ER_QUERY_INTERRUPTED
            if se.code == 1317 {
                return Error::Cancelled;
            }
            return Error::Db(format!("[{}] {}", se.code, se.message));
        }
        Error::Db(e.to_string())
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
