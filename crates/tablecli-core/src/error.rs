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

    /// [`Error::TransactionLost`] for a statement that found the session
    /// already lost with a transaction open, and was not run.
    pub fn transaction_lost_before() -> Self {
        Self::TransactionLost(
            "the session was lost (closed by the server or the network) and the open \
             transaction was rolled back: nothing of it was committed. This statement was not \
             run; the next one runs on a new session"
                .into(),
        )
    }

    /// [`Error::TransactionLost`] for `sql`, which was running inside a
    /// transaction when the session ended (`why`: the driver's or the
    /// server's error). Lost during a `COMMIT` (or `END`), it is not known
    /// whether the transaction was committed.
    pub fn transaction_lost_during(sql: &str, why: &str) -> Self {
        let first = sql
            .trim_start()
            .split(|c: char| !c.is_ascii_alphabetic())
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        Self::TransactionLost(if matches!(first.as_str(), "commit" | "end") {
            format!(
                "the session was lost during the commit ({why}): whether the transaction was \
                 committed is not known. The next statement runs on a new session"
            )
        } else {
            format!(
                "the session was lost during this statement ({why}) and the open transaction \
                 was rolled back: nothing of it was committed. The next statement runs on a new \
                 session"
            )
        })
    }
}

/// Result alias using [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_transaction_says_what_became_of_it() {
        let before = Error::transaction_lost_before().to_string();
        assert!(before.contains("was not run"), "{before}");
        let during = Error::transaction_lost_during("insert into t values (1)", "reset");
        assert!(matches!(during, Error::TransactionLost(_)));
        let during = during.to_string();
        assert!(
            during.contains("(reset)") && during.contains("rolled back"),
            "{during}"
        );
        for sql in ["COMMIT", "  commit work", "end;"] {
            let commit = Error::transaction_lost_during(sql, "eof").to_string();
            assert!(commit.contains("not known"), "{sql}: {commit}");
        }
    }
}
