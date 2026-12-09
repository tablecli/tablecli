//! What the editor's completion offers where a dialect has words of its
//! own: MongoDB's methods, query operators and aggregation stages, and the
//! catalog's names written as its statements write them. The application
//! asks [`Dialect::completer`]; the SQL dialects have none, and the
//! application completes them with SQL's keywords and the catalog's
//! relations and columns, as before.
//!
//! A completer reads the text before the cursor and says what the place
//! there asks for ([`Place`]): the words of the language it takes, and
//! which names of the catalog ([`Wanted`]). The application looks those
//! names up in the catalog (loading what isn't yet, as it does for a
//! table's columns) and asks the place for its suggestions.

use crate::catalog::ObjectKind;
use crate::dialect::Dialect;

/// Suggestions kept at most.
const MAX: usize = 50;

/// One suggestion: the text put in place of what was typed, and a short
/// label saying what it is (`coll`, `field`, `fn`, `op`, `stage`, …).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub text: String,
    pub label: &'static str,
}

/// Names of the catalog a place in a statement takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    /// The connection's databases.
    Databases,
    /// The collections and views of a database (`None`: the one the
    /// connection's statements run in).
    Collections { database: Option<String> },
    /// The fields of a collection or view, nested ones as their path
    /// (`customer.name`).
    Fields {
        database: Option<String>,
        collection: String,
    },
}

/// A name the catalog has, found by the application for a [`Wanted`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub name: String,
    pub kind: ObjectKind,
}

/// How a name is written at a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    /// As it is (`use shop`, `show dbs`).
    Bare,
    /// A collection after `db.`: `orders`, or `getCollection("my orders")`.
    Collection,
    /// A key of a document: bare when it is a plain name, else quoted
    /// (`"customer.name"`).
    Key,
    /// Inside a string opened with this quote: the whole string.
    Quoted(char),
}

/// What the place before the cursor asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// What is typed of the word at the cursor (an opening quote
    /// included): the chosen suggestion replaces it.
    pub prefix: String,
    /// The catalog's names this place takes, if any.
    pub wanted: Option<Wanted>,
    /// The language's words this place takes, in order.
    pub words: Vec<Suggestion>,
    pub(crate) form: Form,
}

/// How a dialect completes its statements. See the module's
/// documentation.
pub trait Completer: Send + Sync {
    /// What the place at the end of `before` (the editor's text up to the
    /// cursor) asks for; `None` where nothing is offered (inside a value,
    /// a comment, or before anything is typed of a key).
    fn place(&self, before: &str) -> Option<Place>;
}

impl Dialect {
    /// How the editor completes this dialect's statements, when not as
    /// SQL: `None` for the SQL dialects (keywords, type names, and the
    /// catalog's relations and columns, which the application has).
    pub fn completer(self) -> Option<&'static dyn Completer> {
        static MONGODB: crate::mongo::Complete = crate::mongo::Complete;
        match self {
            Self::MongoDb => Some(&MONGODB),
            _ => None,
        }
    }
}

fn label(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Database => "db",
        ObjectKind::Collection => "coll",
        ObjectKind::View => "view",
        ObjectKind::Column => "field",
        _ => "",
    }
}

impl Place {
    pub(crate) fn new(
        prefix: &str,
        wanted: Option<Wanted>,
        words: Vec<Suggestion>,
        form: Form,
    ) -> Self {
        Self {
            prefix: prefix.to_owned(),
            wanted,
            words,
            form,
        }
    }

    /// What is typed, without an opening quote.
    fn typed(&self) -> &str {
        match self.form {
            Form::Quoted(q) => self.prefix.strip_prefix(q).unwrap_or(&self.prefix),
            _ => &self.prefix,
        }
    }

    fn write(&self, name: &str, is_name: bool) -> String {
        match self.form {
            Form::Bare => name.to_owned(),
            Form::Collection if is_name => {
                let part = crate::mongo::collection_part(name);
                part.strip_prefix('.').unwrap_or(&part).to_owned()
            }
            Form::Collection => name.to_owned(),
            Form::Key if is_name => crate::mongo::key(name),
            Form::Key => name.to_owned(),
            Form::Quoted('"') => crate::mongo::quote(name),
            Form::Quoted(q) => {
                let escaped = name.replace('\\', "\\\\").replace(q, &format!("\\{q}"));
                format!("{q}{escaped}{q}")
            }
        }
    }

    /// The suggestions here, given the catalog's names for
    /// [`Place::wanted`]: the names, then the words, those that start with
    /// what is typed (ignoring case), each written as the place writes it.
    /// Nothing when the one suggestion left is what is typed.
    pub fn suggestions(&self, known: &[Known]) -> Vec<Suggestion> {
        // Names only where the place takes some.
        let known = if self.wanted.is_some() { known } else { &[] };
        let typed = self.typed().to_lowercase();
        let matches = |s: &str| s.to_lowercase().starts_with(&typed);
        let mut out: Vec<Suggestion> = Vec::new();
        // Names written as they are first (`orders` before
        // `getCollection("order events")`, `customer` before
        // `"customer.name"`), else in the catalog's order.
        let mut names: Vec<(bool, Suggestion)> = known
            .iter()
            .filter(|k| matches(&k.name))
            .map(|k| {
                let text = self.write(&k.name, true);
                let label = label(k.kind);
                (text != k.name, Suggestion { text, label })
            })
            .collect();
        names.sort_by_key(|(written, _)| *written);
        let names = names.into_iter().map(|(_, s)| s);
        let words = self
            .words
            .iter()
            .filter(|w| matches(&w.text))
            .map(|w| Suggestion {
                text: self.write(&w.text, false),
                label: w.label,
            });
        for s in names.chain(words) {
            if !out.iter().any(|o| o.text == s.text) {
                out.push(s);
            }
        }
        if out.len() == 1 && out[0].text == self.prefix {
            out.clear();
        }
        out.truncate(MAX);
        out
    }
}
