# Milestone 12 — the server toolbox

Goal: the features that make tablecli the tool to keep open on a server
and in a team: safer writes on production, connections that set themselves
up (Docker, port-forwards, env vars, project files), richer row and table
views, and an editor that vim users don't have to leave. Ordered roughly by
value; each item is independent.

| # | Task | Status |
|---|---|---|
| 12.1 | Write protection per connection: off / confirm deletes / confirm all writes; warn on `UPDATE`/`DELETE` without `WHERE`; a coloured "prod" badge | Done |
| 12.2 | Browse every database of a Postgres or MySQL server from one connection | Done |
| 12.3 | Completion for tables not loaded yet (names fetched per schema in the background, capped) | Done |
| 12.4 | Reverse foreign keys: from a row, open the rows that reference it | Done |
| 12.5 | Hide columns, remembered per table (reordering later) | Done |
| 12.6 | Row view: one row as field per line; edit a long cell in `$EDITOR` | Done |
| 12.7 | Copy rows as `INSERT` statements; duplicate a row (empty strings already work; DEFAULT is what an untouched new cell gets) | Done |
| 12.8 | Vim editing in the editor: operators with motions, counts, line-wise visual mode, `dd`/`yy`/`p` | Done |
| 12.9 | Project files: `./.tablecli/` with connections and saved queries as `.sql` files, shareable in git | Planned |
| 12.10 | `${env:VAR}` in connection fields; `--password-stdin` for scripts | Done |
| 12.11 | Pre-connect commands (`kubectl port-forward`, SSM…) with wait-for-port, beyond `ssh -L` | Planned |
| 12.12 | Docker discovery: databases in running containers, connect in one key | Planned |
| 12.13 | Richer structure: column comments, CHECK constraints, triggers (unique ones are listed with indexes) | Done |
| 12.14 | History: no duplicates, pin entries, append instead of replace, preview | Planned |
| 12.15 | Connections: folders, duplicate; a demo database to try tablecli without one | Planned |
| 12.16 | Small: suspend with `Ctrl+Z`; column width resize; show text stored in BLOBs as text | Planned |

Notes:

- 12.1 sits between "everything allowed" and `--read-only`, which is too
  strict for daily work on production; the badge colour comes from the
  connection (or a `prod` tag), and settings resolve database → connection →
  global.
- 12.9 and 12.12 keep the rule that adding an adapter touches only its own
  crate: adapters declare their Docker images, credential variables and
  default port; project files reuse the profile format.
- 12.8 keeps `v` for `$EDITOR` only if visual mode moves elsewhere; the key
  list is decided before starting (it changes muscle memory).
