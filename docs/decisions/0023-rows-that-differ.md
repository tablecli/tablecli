# 23. Rows that differ: absent cells, columns added after rows

- **Status:** Accepted (2026-12-08)

## Context

A result's columns were declared once, before its first row
(`RowSink::set_columns`), and every row had a value for each. Documents
and items don't work that way: two MongoDB documents of one collection,
or two DynamoDB items of one table, may have different fields. The
MongoDB adapter took its columns from the first batch of documents and
named the fields first seen later in a warning; the DynamoDB adapter
took them from the first page of items and dropped later attributes
silently (a known gap). Both showed a field a document doesn't have as
NULL, which is a value a document can hold: `{a: null}` and `{}` looked
the same, and a JSON export wrote both as `"a": null`, so it didn't give
the documents back.

## Decision

**A column can join a result after rows were sent, and a cell can be
absent.**

- `Value::Absent`: the row's document doesn't have this field. It is a
  unit variant (`Value` stays 24 bytes). `is_null()` is true for it (it
  holds no value, so sorting, filtering, the chart and `IS NULL` treat
  it as NULL); `is_absent()` tells it apart. It is drawn as a dimmed `·`
  in the grid (NULL is `NULL`, empty text is blank), left out of the
  row view, explained in the cell view, left out of a JSON or JSON
  Lines object (a null field is written `null`), and empty in CSV, TSV
  and plain copies, which have no way to say it.
- `RowSink::add_columns`: columns after the declared ones. Before any
  row has been sent they simply join the declared columns (the rows
  still buffered get `Absent`); after, the buffered rows are sent and a
  new event, `ResultEvent::ColumnsAdded`, follows. Rows sent before it
  are shorter; consumers that keep rows give them `Absent` cells
  (`ui::results::widen`), so every loaded row keeps one cell per column
  and nothing else in the app had to change. The grid keeps the sort,
  filter, hidden columns and order chosen, and re-applies a table's
  hidden columns by name.
- Streaming writers: a JSON or JSON Lines export names the new keys and
  goes on. A CSV or TSV export written to a file gets its header line
  written again at the end, with every column (the rows before the new
  column are shorter, which CSV readers fill). Headless output to a
  pipe can't take its header back: it says on stderr which columns
  follow at the end of the rows.
- The plugin protocol stays version 1. The host says `"documents":
  true` in `hello`; a plugin then sends `columns_added` events and
  `{"t": "absent"}` cells. To a host that doesn't say it, the plugin
  server (`tablecli_plugin::server`) sends what an older host reads:
  the first columns only, a null for an absent cell, and a warning
  naming the fields not shown, as the MongoDB adapter did before. An
  older plugin never sends either, and works with a newer host as
  before. This is the way `messages` was added.
- MongoDB: columns are `_id`, then the fields of the first batch in the
  order first seen; each later batch adds the fields it is the first to
  have, typed by their first value in it. DynamoDB: key attributes,
  then the attributes of the first page, alphabetically; each later
  page adds its new ones, alphabetically.

## Alternatives

- **Read every document before declaring columns.** Defeats streaming
  and the row limit: a million documents read to show the first
  thousand.
- **Re-declare all columns with `Columns` again.** The app takes a
  second `Columns` as a new result set (a script's next statement);
  overloading it would make every consumer guess.
- **Let rows stay shorter than the columns everywhere.** Every reader
  of a row (export, copy, edit, chart, sort, row view) would need to
  treat a missing cell; padding where rows are kept is one function.
- **Show absent as NULL and say so in the footer.** Honest, but loses
  what the plan asks for: documents that export as they are.

## Consequences

- One more `ResultEvent` variant: every exhaustive `match` on it (the
  adapters' test collectors) has an arm for it, even where it never
  comes.
- Adding a column to rows already loaded copies each row once (they are
  boxed slices); a result gains few columns late, and the cost is that
  of loading them.
- The SQL adapters never send `ColumnsAdded` or `Absent`: their results
  are as before.
