//! Comparing two result sets: `:compare` diffs a tab's first two result
//! sets (the same query run twice, or on two databases through two
//! statements); `:compare 2` diffs tab 2's result (before) with this tab's
//! (after). `by col, …` matches rows by those columns; otherwise by the
//! table's primary key when known, else whole rows are compared.
//!
//! The differences open in a new tab: a `change` column (`added`,
//! `removed`, or `changed` shown as a `before` / `after` pair), then the
//! columns of both results, matched by name. Identical rows are left out.

use std::collections::HashMap;

use tablecli_core::{Column, Row, Value};

use crate::app::{App, Outcome};

/// One side of a comparison.
pub(crate) struct Side {
    pub(crate) columns: Vec<Column>,
    pub(crate) rows: Vec<Row>,
}

/// The differences between two sides.
#[derive(Debug, PartialEq)]
pub(crate) struct Diff {
    pub(crate) columns: Vec<Column>,
    pub(crate) rows: Vec<Row>,
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) changed: usize,
    pub(crate) same: usize,
}

/// Values of `row` (with `columns`) in the order of `names`; NULL where
/// the column is missing.
fn aligned(names: &[String], columns: &[Column], row: &Row) -> Vec<Value> {
    names
        .iter()
        .map(|n| {
            columns
                .iter()
                .position(|c| &c.name == n)
                .and_then(|i| row.get(i).cloned())
                .unwrap_or(Value::Null)
        })
        .collect()
}

/// A comparable text for values (types differ across databases: an
/// integer 1 and a decimal "1" both read `1`).
fn text(values: &[Value]) -> String {
    values
        .iter()
        .map(|v| match v {
            Value::Null => "\u{0}".to_owned(),
            v => v.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\u{1f}")
}

/// Compares `before` with `after`, matching rows by the columns in `key`
/// (empty: whole rows).
pub(crate) fn diff(before: &Side, after: &Side, key: &[String]) -> Result<Diff, String> {
    // Columns: those of `after`, then those only in `before`.
    let mut names: Vec<String> = after.columns.iter().map(|c| c.name.clone()).collect();
    for c in &before.columns {
        if !names.contains(&c.name) {
            names.push(c.name.clone());
        }
    }
    for k in key {
        if !names.contains(k) {
            return Err(format!("No column {k} to match rows by"));
        }
    }
    let old: Vec<Vec<Value>> = before
        .rows
        .iter()
        .map(|r| aligned(&names, &before.columns, r))
        .collect();
    let new: Vec<Vec<Value>> = after
        .rows
        .iter()
        .map(|r| aligned(&names, &after.columns, r))
        .collect();
    let key_idx: Vec<usize> = key
        .iter()
        .filter_map(|k| names.iter().position(|n| n == k))
        .collect();
    let key_of = |v: &[Value]| text(&key_idx.iter().map(|&i| v[i].clone()).collect::<Vec<_>>());

    let mut out = Vec::new();
    let mut push = |mark: &str, values: &[Value]| {
        let mut row = Vec::with_capacity(values.len() + 1);
        row.push(Value::Text(mark.into()));
        row.extend(values.iter().cloned());
        out.push(row.into_boxed_slice());
    };
    let (mut added, mut removed, mut changed, mut same) = (0, 0, 0, 0);
    if key_idx.is_empty() {
        // Whole rows, as multisets: a row twice before and once after is
        // one removal.
        let mut left: HashMap<String, usize> = HashMap::new();
        for r in &old {
            *left.entry(text(r)).or_default() += 1;
        }
        for r in &new {
            match left.get_mut(&text(r)) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    same += 1;
                }
                _ => {
                    added += 1;
                    push("added", r);
                }
            }
        }
        for r in &old {
            if let Some(n) = left.get_mut(&text(r))
                && *n > 0
            {
                *n -= 1;
                removed += 1;
                push("removed", r);
            }
        }
    } else {
        let mut by_key: HashMap<String, usize> = HashMap::new();
        for (i, r) in old.iter().enumerate() {
            if by_key.insert(key_of(r), i).is_some() {
                return Err(format!(
                    "{} doesn't identify rows: a value repeats in the first result",
                    key.join(", ")
                ));
            }
        }
        let mut matched = vec![false; old.len()];
        let mut seen = std::collections::HashSet::new();
        for r in &new {
            let k = key_of(r);
            if !seen.insert(k.clone()) {
                return Err(format!(
                    "{} doesn't identify rows: a value repeats in the second result",
                    key.join(", ")
                ));
            }
            match by_key.get(&k) {
                Some(&i) => {
                    matched[i] = true;
                    if text(&old[i]) == text(r) {
                        same += 1;
                    } else {
                        changed += 1;
                        push("changed: before", &old[i]);
                        push("changed: after", r);
                    }
                }
                None => {
                    added += 1;
                    push("added", r);
                }
            }
        }
        for (i, r) in old.iter().enumerate() {
            if !matched[i] {
                removed += 1;
                push("removed", r);
            }
        }
    }
    let mut columns = vec![Column::new("change", "text")];
    columns.extend(names.iter().map(|n| {
        let ty = after
            .columns
            .iter()
            .chain(&before.columns)
            .find(|c| &c.name == n)
            .map(|c| c.type_name.clone())
            .unwrap_or_default();
        Column::new(n.clone(), ty)
    }));
    Ok(Diff {
        columns,
        rows: out,
        added,
        removed,
        changed,
        same,
    })
}

impl App {
    /// `:compare [tab] [by col, …]`.
    pub(crate) fn compare(&mut self, other_tab: Option<usize>, key: Vec<String>) {
        let here = self.tab;
        let side = |r: &crate::ui::results::Results| {
            r.has_result_set().then(|| {
                (
                    Side {
                        columns: r.columns().to_vec(),
                        rows: r.shown_rows(),
                    },
                    r.summary.as_ref().is_some_and(|s| s.truncated),
                )
            })
        };
        let picked = match other_tab {
            Some(n) => {
                let Some(other) = n.checked_sub(1).filter(|&i| i < self.tabs.len()) else {
                    self.status = Some(Outcome::Error(format!("No tab {n}")));
                    return;
                };
                if other == here {
                    self.status = Some(Outcome::Error(
                        "Compare with another tab: :compare 2 (its number in the tab bar)".into(),
                    ));
                    return;
                }
                side(self.tabs[other].results())
                    .zip(side(self.tabs[here].results()))
                    .map(|(b, a)| (b, a, self.tabs[other].name.clone()))
            }
            None => {
                let (sets, _) = self.tabs[here].result_sets();
                if sets.len() < 2 {
                    self.status = Some(Outcome::Error(
                        "Run two queries in this tab, or :compare 2 to compare with tab 2".into(),
                    ));
                    return;
                }
                side(&sets[0])
                    .zip(side(&sets[1]))
                    .map(|(b, a)| (b, a, "result 1".to_owned()))
            }
        };
        let Some(((b, b_cut), (a, a_cut), before_name)) = picked else {
            self.status = Some(Outcome::Error("Both sides need a result to compare".into()));
            return;
        };
        let truncated = b_cut || a_cut;
        // Without `by`, the table's primary key when both sides have it
        // (and it makes rows unique).
        let key = if key.is_empty() {
            self.result_source()
                .and_then(|src| self.structure(src.session, &src.path))
                .map(|info| {
                    info.row_key()
                        .into_iter()
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .filter(|pk| {
                    !pk.is_empty()
                        && pk.iter().all(|k| {
                            a.columns.iter().any(|c| &c.name == k)
                                && b.columns.iter().any(|c| &c.name == k)
                        })
                })
                .unwrap_or_default()
        } else {
            key
        };
        let d = match diff(&b, &a, &key) {
            Ok(d) => d,
            Err(e) => {
                self.status = Some(Outcome::Error(e));
                return;
            }
        };
        let name = format!("{before_name} → {}", self.tabs[here].name);
        self.new_tab(Some("compare".into()));
        let tab = &mut self.tabs[self.tab];
        tab.begin_result_set(0, d.columns);
        tab.streaming().append(d.rows);
        self.set_focus(crate::app::Focus::Results);
        let matched = if key.is_empty() {
            "whole rows".to_owned()
        } else {
            format!("rows matched by {}", key.join(", "))
        };
        self.status = Some(Outcome::Info(format!(
            "{name}: {} added, {} removed, {} changed, {} the same ({matched}){}",
            d.added,
            d.removed,
            d.changed,
            d.same,
            if truncated {
                "; a side was cut at the row limit, so this compares only its first rows"
            } else {
                ""
            }
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(cols: &[&str], rows: &[&[i64]]) -> Side {
        Side {
            columns: cols.iter().map(|c| Column::new(*c, "int")).collect(),
            rows: rows
                .iter()
                .map(|r| {
                    r.iter()
                        .map(|v| Value::Int(*v))
                        .collect::<Vec<_>>()
                        .into_boxed_slice()
                })
                .collect(),
        }
    }

    fn marks(d: &Diff) -> Vec<String> {
        d.rows
            .iter()
            .map(|r| {
                format!(
                    "{} {}",
                    r[0],
                    r[1..]
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                )
            })
            .collect()
    }

    #[test]
    fn keyed_rows_added_removed_changed() {
        let before = side(&["id", "n"], &[&[1, 10], &[2, 20], &[3, 30]]);
        let after = side(&["id", "n"], &[&[1, 10], &[2, 21], &[4, 40]]);
        let d = diff(&before, &after, &["id".into()]).expect("diff");
        assert_eq!(
            marks(&d),
            [
                "changed: before 2,20",
                "changed: after 2,21",
                "added 4,40",
                "removed 3,30"
            ]
        );
        assert_eq!((d.added, d.removed, d.changed, d.same), (1, 1, 1, 1));
        assert_eq!(d.columns[0].name, "change");
    }

    #[test]
    fn whole_rows_as_multisets() {
        let before = side(&["a"], &[&[1], &[1], &[2]]);
        let after = side(&["a"], &[&[1], &[3]]);
        let d = diff(&before, &after, &[]).expect("diff");
        assert_eq!(marks(&d), ["added 3", "removed 1", "removed 2"]);
        assert_eq!(d.same, 1);
    }

    #[test]
    fn columns_matched_by_name_and_bad_keys() {
        let before = side(&["id", "old"], &[&[1, 5]]);
        let after = side(&["new", "id"], &[&[7, 1]]);
        let d = diff(&before, &after, &["id".into()]).expect("diff");
        let names: Vec<&str> = d.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["change", "new", "id", "old"]);
        assert_eq!(
            marks(&d),
            ["changed: before NULL,1,5", "changed: after 7,1,NULL"]
        );
        assert!(diff(&before, &after, &["nope".into()]).is_err());
        let dup = side(&["id"], &[&[1], &[1]]);
        let err = diff(&dup, &after, &["id".into()]).expect_err("repeated key");
        assert!(err.contains("repeats"));
    }

    #[test]
    fn compare_command_in_the_app() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            tx,
            None,
            None,
            std::sync::Arc::new(tablecli_store::MemoryStore::default()),
        );
        app.dismiss_overlays();
        let fill = |app: &mut crate::app::App, statement, rows: &[&[i64]]| {
            let tab = &mut app.tabs[app.tab];
            tab.begin_result_set(
                statement,
                vec![Column::new("id", "int"), Column::new("n", "int")],
            );
            tab.streaming().append(side(&["id", "n"], rows).rows);
        };
        // Two result sets in one tab.
        fill(&mut app, 0, &[&[1, 10], &[2, 20]]);
        fill(&mut app, 1, &[&[1, 10], &[2, 22]]);
        app.run_command(":compare by id");
        assert_eq!(app.tabs[app.tab].name, "compare");
        let r = app.tabs[app.tab].results();
        assert_eq!(r.row_count(), 2, "{:?}", app.status);
        assert!(
            matches!(&app.status, Some(Outcome::Info(m)) if m.contains("1 changed, 1 the same")),
            "{:?}",
            app.status
        );
        // Another tab, whole rows.
        app.new_tab(None);
        fill(&mut app, 0, &[&[1, 10], &[3, 30]]);
        app.run_command(":compare 1");
        assert!(
            matches!(&app.status, Some(Outcome::Info(m)) if m.contains("1 added, 1 removed")),
            "{:?}",
            app.status
        );
        app.run_command(":compare 99");
        assert!(matches!(&app.status, Some(Outcome::Error(m)) if m == "No tab 99"));
    }
}
