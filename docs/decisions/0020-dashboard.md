# 20. The dashboard: pages as data from the adapter, a connection of its own on a server, nothing polled in the background

## Context

Milestone 28 puts what an administrator asks a database first one click
away: who is connected, what runs, who blocks whom, how busy and how big
the server is. Each database answers these from its own views
(`pg_stat_activity`, the MySQL process list, SQLite pragmas), differently
in each version, and some of the answers need a privilege or an extension
the user may not have.

Three questions decide its shape: where the knowledge of those views
lives, which connection asks them, and when they are asked.

## Decision

### Pages are data an adapter returns

`Connection::dashboard()` returns a list of pages (`tablecli_core::dashboard`).
A page has a short name, a title, a line saying what it shows, and is one
of four kinds:

- **figures**: a query returning one row, and for each figure the column
  it reads, a label, a unit (count, bytes, percentage, seconds, text), an
  optional column holding its maximum, and whether it is a counter;
- **rows**: a query whose rows go in the grid, with actions on a row (a
  statement with `{column}` places filled with literals, and whether it
  writes);
- **actions**: maintenance actions, each saying what it does and locks;
- **note**: what the page needs and how to get it.

The adapter writes the queries for the server it reaches, after looking at
its version and at what is installed, and says with a note what the role
or the server can't give. The application draws pages and runs them; it
knows nothing of any database's views. The plugin protocol carries the
same pages as JSON (`dashboard`, behind a capability).

Whether there is a dashboard, and on which connection it runs, is a
capability (`Capabilities::dashboard`: none, the tab's connection, or one
of its own), known before connecting. The plan had it in `dashboard()`'s
answer; but on a server the question itself must go over the dashboard's
own connection, so the application must know before asking.

Every query is a read that passes the read-only guard as it is. A value
of a row reaches a statement only through `sql_literal`. Actions that
write are not offered on a read-only connection and always ask first.

A rows page is the grid itself: its rows are a `Results`, the one the
grid's sort, filter, copy and export already work on, and the tab shows
it as it shows a result set. A refreshed reading keeps the grid's cursor,
sort and filter when the columns are the same.

### A connection of its own on a server

A server session runs one statement at a time. A dashboard on the tab's
connection would wait behind the very query one opens it to look at, and
its row action (cancel that query) could never run. So the dashboard of a
server adapter opens a second connection when it is first shown, and
closes it with its tab, when its connection is closed, and when tablecli
ends.

It is opened from the session's settings as they were used: through the
same SSH tunnel or before-connect process (kept alive by whichever of the
two connections lasts longer, and stopped by the same `close_all` on
exit), with the secrets the first connection was opened with, so neither
the before-connect command, the password command nor the keychain is
asked again, and no password prompt appears. Those secrets stay in
memory, wrapped, for as long as the session is connected. If the second
connection can't be opened (the server is at its limit), the dashboard
says so and uses the tab's connection, taking its turn like a plan does.

### Nothing is polled in the background

A page asks the server when it is first shown and when the user refreshes
it. A switch repeats the page shown every 5 seconds, off at first, and
stops when another tab is in front, when the connection is lost, and
after an error. A tab in the background asks nothing; a dashboard tab
restored at start asks nothing, and opens no connection, until the user
asks it to load (`Enter`, `r`, `↻`, its page label), even when it is the
tab in front, as a restored browsed table waits for `Enter`.

The timer of the repeat (and of the overview's second reading, a second
after the first, for its rates) is a deadline the event loop waits for,
not a task: no task holds the message sender while nothing runs, so the
tests' `settle` can tell that the work is done, and no reading is left in
flight for a tab that went to the background. A counter is shown as the
rate between two readings, and as `…` until there are two.

## Alternatives considered

- **Pages as code in the application, per database.** Simplest for the
  first database, but every adapter would then need code in the binary
  (against rule 5), and a plugin could have no dashboard.
- **Queries shipped as SQL files and run by the application.** Data, but
  a query depends on the server's version and on what is installed; the
  adapter, which connects, is where that is known.
- **The tab's connection, taking its turn.** No second connection to
  manage, but the dashboard would show nothing while a long query runs,
  which is when one opens it, and couldn't cancel that query. Kept only
  as the fallback.
- **A pool of connections per session.** More connections than needed and
  more to close; a dashboard runs one page at a time.
- **Opening the second connection like the first.** It would run the
  before-connect command again (a second port-forward), and ask the
  keychain or the password command again (the OS can prompt).
- **A background task for the repeat.** Easy to write, but it holds the
  message sender while it sleeps, so tests can't tell when work is done,
  and a reading started before the tab left the front still runs.

## Consequences

- Adding a database's dashboard is work in its adapter only, testable
  against a real server in the adapter's crate.
- A server sees two connections from tablecli while its dashboard is
  open; the Sessions page marks the dashboard's own.
- The secrets of a connected session stay in memory for as long as it is
  connected.
- What the dashboard can show is bounded by the four page kinds; a richer
  page (figures over time) is a new kind in core and in the protocol.
