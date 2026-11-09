//! Streaming result delivery from adapters to the UI (ADR 0003).
//!
//! An adapter receives a [`RowSink`], declares its columns, pushes rows and
//! finally calls [`RowSink::finish`], which is the *only* way to obtain the
//! [`ExecSummary`] that `execute` must return. Rows are buffered into batches and
//! sent over a bounded channel; the consumer receives [`ResultEvent`]s.
//!
//! Blocking adapters receive a [`BlockingRowSink`] instead, which has the same
//! API with synchronous methods. Keeping the two as distinct types means a
//! blocking send can never be issued from async code by accident.

use std::ops::ControlFlow;

use tokio::sync::mpsc;

use crate::value::{Column, Row, Value};

/// Default number of rows per batch sent to the consumer.
pub const DEFAULT_BATCH_SIZE: usize = 512;
/// Default channel capacity, in batches.
pub const DEFAULT_CHANNEL_CAPACITY: usize = 8;

/// Messages sent from a running statement to the consumer.
#[derive(Debug, Clone, PartialEq)]
pub enum ResultEvent {
    /// Column metadata; always sent before the first [`ResultEvent::Rows`].
    Columns(Vec<Column>),
    /// A batch of rows.
    Rows(Vec<Row>),
}

/// Outcome of one statement. Obtainable only through `finish`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecSummary {
    /// Whether the statement produced a result set (even an empty one).
    pub has_result_set: bool,
    /// Rows delivered to the consumer.
    pub rows: u64,
    /// `true` when more rows existed than the limit allowed.
    pub truncated: bool,
    /// Rows inserted/updated/deleted, when the driver reports it.
    pub rows_affected: Option<u64>,
    /// `true` when the result stopped because it hit the memory cap
    /// (`truncated` is then also set).
    pub memory_capped: bool,
}

/// Shared state behind both sink flavours.
#[derive(Debug)]
struct SinkState {
    tx: mpsc::Sender<ResultEvent>,
    limit: Option<u64>,
    batch_size: usize,
    columns: Option<Vec<Column>>,
    columns_sent: bool,
    buffer: Vec<Row>,
    rows: u64,
    truncated: bool,
    disconnected: bool,
    /// Memory budget for the delivered rows, and what they use so far.
    max_bytes: Option<usize>,
    bytes: usize,
    memory_capped: bool,
}

/// What to do after accepting a row.
enum Accept {
    /// Keep going.
    Continue,
    /// Buffer is full; flush, then keep going.
    Flush,
    /// Limit reached or consumer gone; flush and stop.
    Stop,
}

impl SinkState {
    fn new(tx: mpsc::Sender<ResultEvent>, limit: Option<u64>, batch_size: usize) -> Self {
        Self {
            tx,
            limit,
            batch_size: batch_size.max(1),
            columns: None,
            columns_sent: false,
            buffer: Vec::new(),
            rows: 0,
            truncated: false,
            disconnected: false,
            max_bytes: None,
            bytes: 0,
            memory_capped: false,
        }
    }

    fn accept(&mut self, row: Vec<Value>) -> Accept {
        if self.disconnected || self.truncated {
            return Accept::Stop;
        }
        if self.limit.is_some_and(|limit| self.rows >= limit) {
            // This is the `limit + 1`-th row: it proves the result was truncated.
            self.truncated = true;
            return Accept::Stop;
        }
        let size = std::mem::size_of::<Row>() + row.iter().map(Value::heap_size).sum::<usize>();
        if self.max_bytes.is_some_and(|max| self.bytes + size > max) {
            // Over the memory budget: stop instead of growing until the
            // process is killed (keeps what was delivered so far).
            self.truncated = true;
            self.memory_capped = true;
            return Accept::Stop;
        }
        self.bytes += size;
        self.buffer.push(row.into_boxed_slice());
        self.rows += 1;
        if self.limit.is_some_and(|limit| self.rows >= limit) {
            // Keep accepting one more row to detect truncation, but flush now so
            // the consumer sees everything even if the adapter stops here.
            return Accept::Flush;
        }
        if self.buffer.len() >= self.batch_size {
            Accept::Flush
        } else {
            Accept::Continue
        }
    }

    /// Events to send for a flush, in order.
    fn take_pending(&mut self) -> Vec<ResultEvent> {
        let mut events = Vec::with_capacity(2);
        if !self.columns_sent && self.columns.is_some() {
            self.columns_sent = true;
            events.push(ResultEvent::Columns(
                self.columns.clone().unwrap_or_default(),
            ));
        }
        if !self.buffer.is_empty() {
            let cap = self.batch_size.min(1024);
            let batch = std::mem::replace(&mut self.buffer, Vec::with_capacity(cap));
            events.push(ResultEvent::Rows(batch));
        }
        events
    }

    fn summary(&self, rows_affected: Option<u64>) -> ExecSummary {
        ExecSummary {
            has_result_set: self.columns.is_some(),
            rows: self.rows,
            truncated: self.truncated,
            rows_affected,
            memory_capped: self.memory_capped,
        }
    }

    fn after_flush(&self, accept: Accept) -> ControlFlow<()> {
        match accept {
            Accept::Stop => ControlFlow::Break(()),
            _ if self.disconnected => ControlFlow::Break(()),
            _ => ControlFlow::Continue(()),
        }
    }
}

/// Async sink handed to [`crate::Connection::execute`].
#[derive(Debug)]
pub struct RowSink {
    state: SinkState,
}

impl RowSink {
    /// Creates a sink sending to `tx`. `limit = None` means unlimited.
    pub fn new(tx: mpsc::Sender<ResultEvent>, limit: Option<u64>) -> Self {
        Self::with_batch_size(tx, limit, DEFAULT_BATCH_SIZE)
    }

    /// Like [`RowSink::new`] with a custom batch size.
    pub fn with_batch_size(
        tx: mpsc::Sender<ResultEvent>,
        limit: Option<u64>,
        batch_size: usize,
    ) -> Self {
        Self {
            state: SinkState::new(tx, limit, batch_size),
        }
    }

    /// Caps the memory the delivered rows may use (estimated); `None` means
    /// no cap.
    #[must_use]
    pub fn with_max_bytes(mut self, max_bytes: Option<usize>) -> Self {
        self.state.max_bytes = max_bytes;
        self
    }

    /// The row limit (`None` = unlimited), e.g. to pass on to a plugin.
    pub fn limit(&self) -> Option<u64> {
        self.state.limit
    }

    /// Creates a sink and the receiver for its events.
    pub fn channel(limit: Option<u64>) -> (Self, mpsc::Receiver<ResultEvent>) {
        let (tx, rx) = mpsc::channel(DEFAULT_CHANNEL_CAPACITY);
        (Self::new(tx, limit), rx)
    }

    /// Declares the result columns. Call once, before pushing rows, for every
    /// statement that returns a result set — even an empty one.
    pub fn set_columns(&mut self, columns: Vec<Column>) {
        self.state.columns = Some(columns);
    }

    /// Pushes a row. Returns [`ControlFlow::Break`] when the adapter should stop
    /// fetching (limit reached or the consumer went away).
    pub async fn push(&mut self, row: Vec<Value>) -> ControlFlow<()> {
        let accept = self.state.accept(row);
        if !matches!(accept, Accept::Continue) {
            self.flush().await;
        }
        self.state.after_flush(accept)
    }

    async fn flush(&mut self) {
        for event in self.state.take_pending() {
            if self.state.tx.send(event).await.is_err() {
                self.state.disconnected = true;
                break;
            }
        }
    }

    /// Flushes remaining rows and returns the statement summary.
    pub async fn finish(mut self, rows_affected: Option<u64>) -> ExecSummary {
        self.flush().await;
        self.state.summary(rows_affected)
    }

    /// Converts into the blocking flavour, for use on a dedicated thread.
    pub fn into_blocking(self) -> BlockingRowSink {
        BlockingRowSink { state: self.state }
    }
}

/// Blocking sink handed to [`crate::BlockingConnection::execute`]. Must only be
/// used outside the async runtime (e.g. on a dedicated worker thread).
#[derive(Debug)]
pub struct BlockingRowSink {
    state: SinkState,
}

impl BlockingRowSink {
    /// See [`RowSink::set_columns`].
    pub fn set_columns(&mut self, columns: Vec<Column>) {
        self.state.columns = Some(columns);
    }

    /// See [`RowSink::push`].
    pub fn push(&mut self, row: Vec<Value>) -> ControlFlow<()> {
        let accept = self.state.accept(row);
        if !matches!(accept, Accept::Continue) {
            self.flush();
        }
        self.state.after_flush(accept)
    }

    fn flush(&mut self) {
        for event in self.state.take_pending() {
            if self.state.tx.blocking_send(event).is_err() {
                self.state.disconnected = true;
                break;
            }
        }
    }

    /// See [`RowSink::finish`].
    pub fn finish(mut self, rows_affected: Option<u64>) -> ExecSummary {
        self.flush();
        self.state.summary(rows_affected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(i: i64) -> Vec<Value> {
        vec![Value::Int(i)]
    }

    async fn collect(mut rx: mpsc::Receiver<ResultEvent>) -> (Option<Vec<Column>>, Vec<i64>) {
        let mut cols = None;
        let mut values = Vec::new();
        while let Some(ev) = rx.recv().await {
            match ev {
                ResultEvent::Columns(c) => {
                    assert!(values.is_empty(), "columns must come first");
                    cols = Some(c);
                }
                ResultEvent::Rows(rows) => values.extend(rows.iter().map(|r| match r[0] {
                    Value::Int(i) => i,
                    _ => unreachable!(),
                })),
            }
        }
        (cols, values)
    }

    #[tokio::test]
    async fn limit_plus_one_detects_truncation() {
        let (tx, rx) = mpsc::channel(64);
        let consumer = tokio::spawn(collect(rx));
        let mut sink = RowSink::with_batch_size(tx, Some(3), 2);
        sink.set_columns(vec![Column::new("n", "int")]);
        let mut pushed = 0;
        for i in 0..10 {
            pushed += 1;
            if sink.push(row(i)).await.is_break() {
                break;
            }
        }
        let summary = sink.finish(None).await;
        assert_eq!(pushed, 4, "adapter is stopped on the limit+1-th row");
        assert!(summary.truncated);
        assert_eq!(summary.rows, 3);
        let (cols, values) = consumer.await.expect("consumer task");
        assert_eq!(cols.map(|c| c.len()), Some(1));
        assert_eq!(values, vec![0, 1, 2]);
    }

    #[tokio::test]
    async fn exactly_limit_rows_is_not_truncated() {
        let (sink, rx) = RowSink::channel(Some(2));
        let consumer = tokio::spawn(collect(rx));
        let mut sink = sink;
        sink.set_columns(vec![Column::new("n", "int")]);
        assert!(sink.push(row(1)).await.is_continue());
        assert!(sink.push(row(2)).await.is_continue());
        let summary = sink.finish(None).await;
        assert!(!summary.truncated);
        assert_eq!(consumer.await.expect("consumer").1, vec![1, 2]);
    }

    #[tokio::test]
    async fn empty_result_set_still_sends_columns() {
        let (mut sink, rx) = RowSink::channel(None);
        sink.set_columns(vec![Column::new("a", "")]);
        let summary = sink.finish(None).await;
        assert!(summary.has_result_set);
        let (cols, values) = collect(rx).await;
        assert!(cols.is_some());
        assert!(values.is_empty());
    }

    #[tokio::test]
    async fn statement_without_result_set() {
        let (sink, rx) = RowSink::channel(None);
        let summary = sink.finish(Some(7)).await;
        assert!(!summary.has_result_set);
        assert_eq!(summary.rows_affected, Some(7));
        assert_eq!(collect(rx).await, (None, vec![]));
    }

    #[tokio::test]
    async fn dropped_consumer_stops_adapter() {
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let mut sink = RowSink::with_batch_size(tx, None, 1);
        sink.set_columns(vec![]);
        assert!(sink.push(row(1)).await.is_break());
    }

    #[tokio::test]
    async fn memory_cap_stops_the_result() {
        let (sink, rx) = RowSink::channel(None);
        let mut sink = sink.with_max_bytes(Some(64 * 1024));
        sink.set_columns(vec![Column::new("blob", "text")]);
        let consumer = tokio::spawn(collect_count(rx));
        let mut pushed = 0;
        for _ in 0..10_000 {
            pushed += 1;
            // ~1 KiB per row: the 64 KiB cap stops after ~60 rows.
            if sink
                .push(vec![Value::text("x".repeat(1024))])
                .await
                .is_break()
            {
                break;
            }
        }
        let summary = sink.finish(None).await;
        assert!(summary.memory_capped && summary.truncated);
        assert!(pushed < 100, "stopped early: {pushed}");
        assert_eq!(consumer.await.expect("consumer") as u64, summary.rows);
    }

    async fn collect_count(mut rx: mpsc::Receiver<ResultEvent>) -> usize {
        let mut n = 0;
        while let Some(ev) = rx.recv().await {
            if let ResultEvent::Rows(r) = ev {
                n += r.len();
            }
        }
        n
    }

    #[test]
    fn blocking_sink_streams_batches() {
        let (tx, mut rx) = mpsc::channel(64);
        let mut sink = RowSink::with_batch_size(tx, None, 2).into_blocking();
        sink.set_columns(vec![Column::new("n", "int")]);
        for i in 0..5 {
            assert!(sink.push(row(i)).is_continue());
        }
        let summary = sink.finish(None);
        assert_eq!(summary.rows, 5);
        let mut batches = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            batches.push(ev);
        }
        // columns + [0,1] + [2,3] + [4]
        assert_eq!(batches.len(), 4);
    }
}
