//! What a connection's dashboard shows: pages an adapter returns as data
//! ([`crate::Connection::dashboard`]), which the application draws and
//! runs. A new adapter gets a dashboard without touching the application,
//! and a plugin can have one (ADR 0020).
//!
//! Every query of a page is a read that passes the read-only guard
//! ([`crate::read_only_violation`]) as it is; what writes is a row action
//! that says so ([`RowAction::writes`]), and is run only when the user
//! asks, after a confirmation.

use crate::dialect::Dialect;
use crate::structure::sql_literal;
use crate::value::{Column, Value};

/// Whether an adapter has a dashboard, and on which connection its pages
/// run ([`crate::Capabilities::dashboard`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DashboardSupport {
    /// No dashboard.
    #[default]
    None,
    /// On the tab's connection: a file database, where a second
    /// connection would buy nothing.
    SameConnection,
    /// On a connection of its own, opened with the same settings: on a
    /// server a session runs one statement at a time, and the dashboard
    /// would wait behind the very query one opens it to look at.
    OwnConnection,
}

impl DashboardSupport {
    /// Whether there is a dashboard at all.
    pub fn exists(self) -> bool {
        self != Self::None
    }
}

/// The pages of a dashboard, in the order they are shown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dashboard {
    /// Its pages; the first is shown first.
    pub pages: Vec<Page>,
}

/// One page of a dashboard.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// Short name, the page's label in the strip (`Sessions`).
    pub name: String,
    /// Title shown above the page (`Who is connected and what runs`).
    pub title: String,
    /// One line saying what it shows.
    pub about: String,
    /// What it is.
    pub content: Content,
}

/// What a page is.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// Figures read from one row.
    Figures(Figures),
    /// A query whose rows are shown in the grid.
    Rows(Rows),
    /// Maintenance actions, each saying what it does and what it locks.
    Actions(Vec<Maintenance>),
    /// What this page needs and how to get it (an extension to install, a
    /// role to be granted), shown instead of a page that can't be read.
    Note(String),
}

/// A query returning one row, and how to show its columns.
#[derive(Debug, Clone, PartialEq)]
pub struct Figures {
    /// The query.
    pub sql: String,
    /// The figures, in the order they are shown.
    pub figures: Vec<Figure>,
}

/// One figure of a [`Figures`] page.
#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    /// The column it reads.
    pub column: String,
    /// What it is called on the page.
    pub label: String,
    /// How its value reads.
    pub unit: Unit,
    /// A column holding its maximum (`max_connections` for connections):
    /// the figure is then drawn with a bar.
    pub max: Option<String>,
    /// A counter that only grows (transactions since the server started):
    /// shown as a rate between two readings, never as its value.
    pub counter: bool,
}

/// How a figure's value reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    /// A number of things.
    Count,
    /// A size, shown in KiB, MiB, GiB….
    Bytes,
    /// A percentage (0 to 100).
    Percent,
    /// A duration in seconds, shown in the largest unit that fits.
    Seconds,
    /// Text, shown as it is (a version).
    Text,
}

impl Unit {
    /// Every unit, with its name in text (the plugin protocol).
    const NAMES: [(Unit, &'static str); 5] = [
        (Self::Count, "count"),
        (Self::Bytes, "bytes"),
        (Self::Percent, "percent"),
        (Self::Seconds, "seconds"),
        (Self::Text, "text"),
    ];

    /// The unit's name in text, stable across versions.
    pub fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(u, _)| *u == self)
            .map_or("count", |(_, n)| n)
    }

    /// The unit named `name` (see [`Unit::name`]).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(u, _)| *u)
    }
}

/// A query whose rows are shown in the grid, and what can be done with a
/// row.
#[derive(Debug, Clone, PartialEq)]
pub struct Rows {
    /// The query.
    pub sql: String,
    /// Actions on a row (cancel a query, end a session).
    pub actions: Vec<RowAction>,
}

/// An action on a row of a [`Rows`] page.
#[derive(Debug, Clone, PartialEq)]
pub struct RowAction {
    /// Its name in the menu (`Cancel the query`).
    pub label: String,
    /// One line saying what it does.
    pub about: String,
    /// The statement, with `{column}` where a value of the row goes
    /// (`SELECT pg_cancel_backend({pid})`); `{{` and `}}` are braces.
    /// Values go in as literals ([`RowAction::statement_for`]).
    pub statement: String,
    /// Whether it writes or acts on the server: not offered on a read-only
    /// connection.
    pub writes: bool,
}

/// A maintenance action: run as a statement of the user's, in a tab on
/// the connection's session, after a confirmation showing all of this.
/// Build one with [`Maintenance::new`] (or a literal ending in
/// `..Default::default()`): fields may be added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Maintenance {
    /// Its name (`Vacuum`).
    pub name: String,
    /// What it does, in a sentence.
    pub about: String,
    /// What it locks while it runs.
    pub locks: String,
    /// The statement it runs; for a table, a materialized view or a
    /// dictionary, `{object}` is where its qualified, quoted name goes
    /// (`{object_text}` that name as a string literal, `{name_text}` its
    /// own name and `{database_text}` its database's, as string literals),
    /// and with [`Maintenance::choices`], `{choice}` the one chosen. Use
    /// the verbose form where the database has one: what it says is shown.
    pub statement: String,
    /// What it works on: the database the connection is on (the
    /// dashboard's page lists these, and should name that database), or
    /// a table, materialized view or dictionary (listed from its catalog
    /// menu).
    pub scope: ActionScope,
    /// It can't run inside a transaction (`VACUUM`): it is refused while
    /// one is open, and none is opened for it.
    pub outside_transaction: bool,
    /// For a table, materialized view or dictionary: offered only when
    /// this query's first value is true for it (the object's placeholders
    /// as in `statement`); a refresh `CONCURRENTLY` needs a unique index.
    pub only_if: Option<String>,
    /// For a table, materialized view or dictionary: offered once for
    /// each row of this query (the object's placeholders as in
    /// `statement`), its first column going into the statement at
    /// `{choice}` as a string literal, its last shown after the action's
    /// name; not offered when it has no row. A partition to drop, from
    /// those the table has. Keep it to a list one can read (`LIMIT`).
    pub choices: Option<String>,
}

/// What a [`Maintenance`] action works on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ActionScope {
    /// The connection's database.
    #[default]
    Database,
    /// A table.
    Table,
    /// A materialized view.
    MaterializedView,
    /// A dictionary (ClickHouse).
    Dictionary,
}

impl ActionScope {
    /// Every scope, with its name in text (the plugin protocol).
    const NAMES: [(ActionScope, &'static str); 4] = [
        (Self::Database, "database"),
        (Self::Table, "table"),
        (Self::MaterializedView, "materialized_view"),
        (Self::Dictionary, "dictionary"),
    ];

    /// The scope's name in text, stable across versions.
    pub fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(s, _)| *s == self)
            .map_or("database", |(_, n)| n)
    }

    /// The scope named `name` (see [`ActionScope::name`]).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(s, _)| *s)
    }

    /// The scope of an object of `kind`, if actions have one for it.
    pub fn of(kind: crate::catalog::ObjectKind) -> Option<Self> {
        match kind {
            crate::catalog::ObjectKind::Table => Some(Self::Table),
            crate::catalog::ObjectKind::MaterializedView => Some(Self::MaterializedView),
            crate::catalog::ObjectKind::Dictionary => Some(Self::Dictionary),
            _ => None,
        }
    }
}

impl Maintenance {
    /// An action on the database the connection is on.
    pub fn new(name: &str, about: &str, locks: &str, statement: &str) -> Self {
        Self {
            name: name.to_owned(),
            about: about.to_owned(),
            locks: locks.to_owned(),
            statement: statement.to_owned(),
            ..Self::default()
        }
    }

    /// For a table (`{object}` in the statement).
    #[must_use]
    pub fn for_table(mut self) -> Self {
        self.scope = ActionScope::Table;
        self
    }

    /// For a materialized view (`{object}` in the statement).
    #[must_use]
    pub fn for_materialized_view(mut self) -> Self {
        self.scope = ActionScope::MaterializedView;
        self
    }

    /// For a dictionary (`{object}` in the statement).
    #[must_use]
    pub fn for_dictionary(mut self) -> Self {
        self.scope = ActionScope::Dictionary;
        self
    }

    /// Can't run inside a transaction.
    #[must_use]
    pub fn outside_transaction(mut self) -> Self {
        self.outside_transaction = true;
        self
    }

    /// Offered only when `sql`'s first value is true for the object.
    #[must_use]
    pub fn only_if(mut self, sql: &str) -> Self {
        self.only_if = Some(sql.to_owned());
        self
    }

    /// Offered once for each row of `sql` (see [`Maintenance::choices`]).
    #[must_use]
    pub fn choices(mut self, sql: &str) -> Self {
        self.choices = Some(sql.to_owned());
        self
    }

    /// `text` (its statement, its `only_if` or its `choices`) for the
    /// object at `path`: `{object}` replaced by its qualified, quoted
    /// name, `{object_text}` by that name as a string literal,
    /// `{name_text}` and `{database_text}` by its own name and its
    /// database's as string literals. Fails when the dialect can't name
    /// it.
    pub fn for_object(
        &self,
        text: &str,
        dialect: Dialect,
        path: &crate::catalog::ObjectPath,
    ) -> Result<String, String> {
        let literal =
            |s: &str| crate::structure::quote_literal(dialect, s).map_err(|e| e.to_string());
        let mut text = text.to_owned();
        if text.contains("{object") {
            let name = dialect.qualified_name(path).ok_or_else(|| {
                let what = path.last().map_or("it", |s| s.name.as_str());
                format!("{what} can't be named in SQL here")
            })?;
            text = text
                .replace("{object_text}", &literal(&name)?)
                .replace("{object}", &name);
        }
        if text.contains("{name_text}") {
            let name = path.relation().ok_or("it has no name")?;
            text = text.replace("{name_text}", &literal(&name.name)?);
        }
        if text.contains("{database_text}") {
            let db = path
                .find(crate::catalog::ObjectKind::Database)
                .ok_or("it is in no database")?;
            text = text.replace("{database_text}", &literal(db)?);
        }
        Ok(text)
    }

    /// `text` with `{choice}` replaced by `choice` as a string literal.
    pub fn with_choice(text: &str, dialect: Dialect, choice: &str) -> Result<String, String> {
        if !text.contains("{choice}") {
            return Ok(text.to_owned());
        }
        let literal =
            crate::structure::quote_literal(dialect, choice).map_err(|e| e.to_string())?;
        Ok(text.replace("{choice}", &literal))
    }
}

/// An action as offered for an object: the action (its name followed by
/// the choice, for one of [`Maintenance::choices`]) and its statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offered {
    /// The action, named for its choice.
    pub action: Maintenance,
    /// Its statement for the object (and the choice).
    pub sql: String,
}

/// Whether a value says yes (an `only_if` query's answer).
fn yes(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Int(i)) => *i != 0,
        Some(v) => matches!(v.to_string().as_str(), "t" | "true" | "1"),
        None => false,
    }
}

/// The actions of `actions` offered for the object at `path` (those of
/// its scope), asked of `conn`: each whose `only_if` holds, once for each
/// of its `choices`. An `only_if` that fails (a permission, an older
/// server) leaves its action out; `choices` that fail are the error.
pub async fn offered(
    actions: impl IntoIterator<Item = Maintenance>,
    conn: &dyn crate::Connection,
    dialect: Dialect,
    path: &crate::catalog::ObjectPath,
) -> Result<Vec<Offered>, String> {
    let Some(scope) = path.last().and_then(|p| ActionScope::of(p.kind)) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for action in actions.into_iter().filter(|a| a.scope == scope) {
        if let Some(cond) = &action.only_if {
            let sql = action.for_object(cond, dialect, path)?;
            let ok = crate::collect_rows(conn, &sql)
                .await
                .is_ok_and(|rows| yes(rows.first().and_then(|r| r.first())));
            if !ok {
                continue;
            }
        }
        let sql = action.for_object(&action.statement, dialect, path)?;
        let Some(choices) = &action.choices else {
            out.push(Offered { action, sql });
            continue;
        };
        let query = action.for_object(choices, dialect, path)?;
        let rows = crate::collect_rows(conn, &query)
            .await
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (Some(value), Some(label)) = (row.first(), row.last()) else {
                continue;
            };
            let mut chosen = action.clone();
            chosen.name = format!("{} {label}", action.name);
            out.push(Offered {
                sql: Maintenance::with_choice(&sql, dialect, &value.to_string())?,
                action: chosen,
            });
        }
    }
    Ok(out)
}

impl Page {
    fn new(name: &str, title: &str, about: &str, content: Content) -> Self {
        Self {
            name: name.to_owned(),
            title: title.to_owned(),
            about: about.to_owned(),
            content,
        }
    }

    /// A page of figures read from one row of `sql`.
    pub fn figures(name: &str, title: &str, about: &str, sql: &str, figures: Vec<Figure>) -> Self {
        Self::new(
            name,
            title,
            about,
            Content::Figures(Figures {
                sql: sql.to_owned(),
                figures,
            }),
        )
    }

    /// A page of the rows of `sql`, without actions (add them with
    /// [`Page::action`]).
    pub fn rows(name: &str, title: &str, about: &str, sql: &str) -> Self {
        Self::new(
            name,
            title,
            about,
            Content::Rows(Rows {
                sql: sql.to_owned(),
                actions: Vec::new(),
            }),
        )
    }

    /// A page saying what it needs and how to get it.
    pub fn note(name: &str, title: &str, about: &str, note: &str) -> Self {
        Self::new(name, title, about, Content::Note(note.to_owned()))
    }

    /// A page of maintenance actions.
    pub fn actions(name: &str, title: &str, about: &str, actions: Vec<Maintenance>) -> Self {
        Self::new(name, title, about, Content::Actions(actions))
    }

    /// Adds an action on a row (to a [`Content::Rows`] page; ignored on
    /// others).
    #[must_use]
    pub fn action(mut self, label: &str, about: &str, statement: &str, writes: bool) -> Self {
        if let Content::Rows(rows) = &mut self.content {
            rows.actions.push(RowAction {
                label: label.to_owned(),
                about: about.to_owned(),
                statement: statement.to_owned(),
                writes,
            });
        }
        self
    }

    /// The query the page runs, if it runs one.
    pub fn sql(&self) -> Option<&str> {
        match &self.content {
            Content::Figures(f) => Some(&f.sql),
            Content::Rows(r) => Some(&r.sql),
            Content::Actions(_) | Content::Note(_) => None,
        }
    }
}

impl Figure {
    /// A figure reading `column`, labelled `label`.
    pub fn new(column: &str, label: &str, unit: Unit) -> Self {
        Self {
            column: column.to_owned(),
            label: label.to_owned(),
            unit,
            max: None,
            counter: false,
        }
    }

    /// The column holding its maximum.
    #[must_use]
    pub fn of(mut self, max_column: &str) -> Self {
        self.max = Some(max_column.to_owned());
        self
    }

    /// A counter, shown as a rate between two readings.
    #[must_use]
    pub fn counter(mut self) -> Self {
        self.counter = true;
        self
    }
}

impl RowAction {
    /// The statement for `row` (whose columns are `columns`): each
    /// `{column}` replaced by that column's value as a literal of
    /// `dialect` ([`sql_literal`]), never pasted in as text. Fails for a
    /// column the row doesn't have, a brace that isn't closed, or a value
    /// that can't be written safely.
    pub fn statement_for(
        &self,
        dialect: Dialect,
        columns: &[Column],
        row: &[Value],
    ) -> Result<String, String> {
        let mut out = String::with_capacity(self.statement.len() + 16);
        let mut chars = self.statement.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '{' if chars.peek() == Some(&'{') => {
                    chars.next();
                    out.push('{');
                }
                '}' if chars.peek() == Some(&'}') => {
                    chars.next();
                    out.push('}');
                }
                '{' => {
                    let mut name = String::new();
                    loop {
                        match chars.next() {
                            Some('}') => break,
                            Some(c) => name.push(c),
                            None => return Err(format!("“{{{name}” isn't closed")),
                        }
                    }
                    let i = columns
                        .iter()
                        .position(|c| c.name == name)
                        .ok_or_else(|| format!("the row has no column {name}"))?;
                    let value = row
                        .get(i)
                        .ok_or_else(|| format!("the row has no value for {name}"))?;
                    out.push_str(&sql_literal(dialect, value).map_err(|e| e.to_string())?);
                }
                c => out.push(c),
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cancel() -> RowAction {
        RowAction {
            label: "Cancel".into(),
            about: "Cancels the query".into(),
            statement: "SELECT pg_cancel_backend({pid}) AS {{ok}}".into(),
            writes: true,
        }
    }

    #[test]
    fn a_row_value_goes_in_as_a_literal() {
        let columns = [Column::new("pid", "int4"), Column::new("query", "text")];
        let row = [Value::Int(42), Value::Text("select 1".into())];
        assert_eq!(
            cancel().statement_for(Dialect::Postgres, &columns, &row),
            Ok("SELECT pg_cancel_backend(42) AS {ok}".into())
        );
        // Text is quoted, never pasted: a hostile value stays a string.
        let row = [Value::Text("1); DROP TABLE t; --".into()), Value::Null];
        assert_eq!(
            cancel().statement_for(Dialect::Postgres, &columns, &row),
            Ok("SELECT pg_cancel_backend('1); DROP TABLE t; --') AS {ok}".into())
        );
    }

    #[test]
    fn a_missing_column_or_an_open_brace_is_refused() {
        let columns = [Column::new("query", "text")];
        let row = [Value::Null];
        let e = cancel()
            .statement_for(Dialect::Postgres, &columns, &row)
            .expect_err("no pid");
        assert!(e.contains("no column pid"), "{e}");
        let open = RowAction {
            statement: "SELECT {pid".into(),
            ..cancel()
        };
        assert!(open.statement_for(Dialect::Postgres, &[], &[]).is_err());
    }

    #[test]
    fn an_object_goes_in_quoted() {
        use crate::catalog::{ObjectKind, ObjectPath};
        let path = ObjectPath::root()
            .child(ObjectKind::Schema, "sales data")
            .child(ObjectKind::Table, "Odd \"Name\"");
        let vacuum = Maintenance::new("Vacuum", "a", "b", "VACUUM (VERBOSE) {object}")
            .for_table()
            .outside_transaction();
        assert_eq!(
            vacuum.for_object(&vacuum.statement, Dialect::Postgres, &path),
            Ok(r#"VACUUM (VERBOSE) "sales data"."Odd ""Name""""#.into())
        );
        assert_eq!(
            vacuum.for_object("SELECT {object_text}::regclass", Dialect::Postgres, &path),
            Ok(r#"SELECT '"sales data"."Odd ""Name"""'::regclass"#.into())
        );
        assert!(vacuum.outside_transaction && vacuum.scope == ActionScope::Table);
        for s in [
            ActionScope::Database,
            ActionScope::Table,
            ActionScope::MaterializedView,
            ActionScope::Dictionary,
        ] {
            assert_eq!(ActionScope::from_name(s.name()), Some(s));
        }
        assert_eq!(
            ActionScope::of(ObjectKind::Dictionary),
            Some(ActionScope::Dictionary)
        );
        // The database and the name apart, and a choice.
        let path = ObjectPath::root()
            .child(ObjectKind::Database, "it's")
            .child(ObjectKind::Table, "a`b");
        let drop = Maintenance::new(
            "Drop",
            "a",
            "b",
            "ALTER TABLE {object} DROP PARTITION ID {choice}",
        )
        .for_table()
        .choices("SELECT 1 FROM t WHERE database = {database_text} AND table = {name_text}");
        assert_eq!(
            drop.for_object(
                drop.choices.as_deref().unwrap_or(""),
                Dialect::ClickHouse,
                &path
            ),
            Ok(r"SELECT 1 FROM t WHERE database = 'it\'s' AND table = 'a`b'".into())
        );
        let sql = drop
            .for_object(&drop.statement, Dialect::ClickHouse, &path)
            .expect("named");
        assert_eq!(
            Maintenance::with_choice(&sql, Dialect::ClickHouse, "2024'01"),
            Ok(r"ALTER TABLE `it's`.`a\`b` DROP PARTITION ID '2024\'01'".into())
        );
        assert!(
            drop.for_object("{database_text}", Dialect::ClickHouse, &ObjectPath::root())
                .is_err()
        );
    }

    #[test]
    fn builders_and_names() {
        let page = Page::rows("Sessions", "Sessions", "Who is connected", "SELECT 1").action(
            "Cancel",
            "Cancels",
            "SELECT {pid}",
            true,
        );
        assert_eq!(page.sql(), Some("SELECT 1"));
        assert!(matches!(&page.content, Content::Rows(r) if r.actions.len() == 1));
        let f = Figure::new("xact", "Transactions", Unit::Count)
            .counter()
            .of("max");
        assert!(f.counter && f.max.as_deref() == Some("max"));
        for u in [
            Unit::Count,
            Unit::Bytes,
            Unit::Percent,
            Unit::Seconds,
            Unit::Text,
        ] {
            assert_eq!(Unit::from_name(u.name()), Some(u));
        }
        assert!(DashboardSupport::OwnConnection.exists() && !DashboardSupport::None.exists());
        assert_eq!(Page::note("Q", "Q", "q", "install it").sql(), None);
    }
}
