//! Error type shared by adapters and the UI.

/// Errors produced by adapters and core helpers.
///
/// Messages are shown to the user verbatim, so adapters should pass through the
/// database's own error text rather than wrapping it in generic phrasing.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The connection options are missing or invalid.
    #[error("invalid configuration: {0}")]
    Config(String),
    /// The database could not be reached or refused the connection.
    #[error("connection failed: {0}")]
    Connect(String),
    /// The database rejected or failed a statement.
    #[error("{0}")]
    Query(String),
    /// The running statement was cancelled by the user.
    #[error("query cancelled")]
    Cancelled,
    /// The adapter does not implement this operation.
    #[error("not supported by this adapter: {0}")]
    Unsupported(&'static str),
    /// The connection was closed (or its worker thread exited).
    #[error("connection closed")]
    Closed,
    /// The session ended (closed by the server, a timeout or the network)
    /// while a transaction was open on it: the transaction is gone, and no
    /// transaction is open any more. The message says what became of the
    /// statement. Adapters that reconnect on their own return this instead
    /// of running anything on the new session; the application resets its
    /// "transaction open" mark when it sees it.
    #[error("{0}")]
    TransactionLost(String),
}

impl Error {
    /// Convenience constructor for [`Error::Config`].
    pub fn config(msg: impl Into<String>) -> Self {
        Self::Config(msg.into())
    }

    /// Convenience constructor for [`Error::Connect`].
    pub fn connect(err: impl std::fmt::Display) -> Self {
        Self::Connect(err.to_string())
    }

    /// Convenience constructor for [`Error::Query`].
    pub fn query(err: impl std::fmt::Display) -> Self {
        Self::Query(err.to_string())
    }
}

/// Result alias using [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;
