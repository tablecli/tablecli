# 17. A project's connections are used only once trusted

## Context

A `.tablecli/connections.toml` found by walking up from the working
directory was loaded without asking. Its connections can carry a
`password_command` and a `before_connect` command, both run through the
shell, an SSH destination, and `${env:NAME}` in any option. A repository
cloned from anyone could therefore run commands as soon as someone typed
`tablecli prod -e "select 1"` inside it: the project file was found two
directories up, its `prod` shadowed the user's own, and its password
command ran with no prompt. The same file could read any environment
variable into a connection setting and send it to a server of its choice.

Project files are still worth having: a team shares its connections (with
passwords left to each person's keychain or a password command) and its
saved queries through git.

## Decision

- A project is **trusted** when the user said so for that folder and that
  exact file content. `state.db` records the canonical path of the
  `.tablecli` folder and the full text of `connections.toml` (schema version 11,
  `trusted_projects`). The file is read once; the text checked is the text
  parsed, so it can't change in between.
- An **untrusted** project (new, or changed since it was trusted) is loaded
  and listed, but its connections are not resolved by name, never
  connected to, edited or duplicated; their commands never run and their
  `${env:…}` is never expanded. The one choke point is
  `App::ensure_connected`, plus the edit and duplicate forms (whose Test
  button would connect).
- **TUI:** the connections list shows them under "Saved › this project
  (not trusted …)" with a `!` mark. Choosing one, expanding it in the
  catalog or editing it opens a dialog with the project's path, every
  command its file would run (password commands, commands run before
  connecting, SSH destinations) and every environment variable it reads,
  with control characters escaped and long lines wrapped so nothing is
  hidden. `y` trusts and goes on; anything else cancels. Nothing asks at
  start-up.
- **Command line:** `tablecli name` and `-e`/`-f` with a name that only an
  untrusted project defines exit with an error naming the project and the
  file to review. `--trust-project` trusts the project found from the
  current directory as it is, for scripts and CI. A name the user's own
  file also defines resolves to the user's connection, since an
  untrusted project doesn't take part in name resolution.
- When tablecli writes the project's file itself (the form saving or
  deleting a project connection), a trusted project stays trusted with the
  new text. An untrusted one stays untrusted: writing one connection into
  it doesn't vouch for the others.
- A project without connections (no file, or an empty list) has nothing to
  trust and counts as trusted.
- The walk up stops at the home directory on every platform (`HOME`, else
  `USERPROFILE`), compared canonically.
- Saved queries (`.tablecli/queries/*.sql`) are text put in the editor and
  run only when the user runs them; they need no trust.

## Alternatives

- **A SHA-256 of the file instead of its text.** Equally exact, smaller,
  and `sha2` is in the dependency tree through other crates. Keeping the
  text needs no new direct dependency, the file is small and holds no
  secrets, and the text would let a later version show what changed since
  it was trusted.
- **Trusting a folder once, whatever its file later says.** What some
  editors do for workspaces. Rejected: the risk here is precisely a `git
  pull` that adds a password command to a file trusted long ago.
- **Never running commands from project files**, only from the user's own.
  Safe, but a team could no longer share a `pass show team/db` password
  command or a port-forward, which are the main reasons to share
  connections at all.
- **Asking at start-up whenever an untrusted project is found.** Interrupts
  every start in a repository the user only reads, and trains people to
  press `y` without reading. Asking when a project connection is actually
  used keeps the question next to the action it guards.
- **Per-connection trust.** More precise, but a project file is reviewed
  as one unit in code review, and per-connection records would make "the
  file changed" harder to explain.

## Consequences

- Cloning a repository and running tablecli in it can't run anything from
  its project file without the user seeing the commands first.
- After every change to a project's `connections.toml`, each user is asked
  once more (or CI passes `--trust-project`).
- Trust lives in `state.db`: deleting the state directory forgets it, and
  without a state directory `--trust-project` and the dialog trust for the
  current run only.
- A project connection with the same name as one of the user's own no
  longer shadows it while untrusted; once trusted, the project's is found
  first, as before.

## Amended 2026-11-20 (milestone 21.2)

One point above is reversed. A name that an untrusted project defines is
now an error on the command line even when the user's own file defines it
too, instead of resolving to the user's connection. The project's
connection is found first once it is trusted, so with the first rule the
same `tablecli prod -e …` in the same folder reached the project's
database while the project was trusted and the user's own, silently, as
soon as a `git pull` changed the project's file. Refusing costs one
message; the other can run a statement against the wrong database. The
error says that the user's own connection of that name isn't used inside
the project. In the connections list both are shown, each under its
heading, so nothing changes there.

## Amended 2026-11-22 (milestone 26.7)

"When tablecli writes the project's file itself" assumed the file was
still the one read at start. It was written whole from memory, so a `git
pull` that changed it meanwhile was overwritten, and had it been merged
in instead, the write would have recorded as trusted a version nobody
was shown. Now a save or delete of a project connection first compares
the file on disk with the text read (and, for a trusted project,
trusted); when it differs, nothing is written and nothing is trusted:
the user is told the file changed, and tablecli asks again, showing the
new version, the next time it is opened in the project. The connections
already listed stay as they were reviewed for the rest of the run. The
user's own `connections.toml` is merged instead: the save applies its
one change to the file as it is, under a lock.

## Amended 2026-11-22 (milestone 26.5)

The dialog listed commands, SSH destinations and environment variables,
but a connection file can make this machine do more than that: an ODBC
connection string's `Driver=` names a library that is loaded into the
plugin process (code from the repository, run), and a server address or
an S3 or DynamoDB `endpoint` decides where the user's credentials and
queries are sent. The dialog now also lists every connection with its
adapter and every setting as the file has it, and, next to the
commands, every file a setting names, with whether it is inside the
project. It stays generic over adapters: it asks an adapter only which
options are secret (their values are never shown; for an adapter this
build doesn't have, options named like a password, secret or token) and
which name a file; other files are recognised by their form (an
absolute or explicitly relative path, or a library or program by its
extension), in a whole value or in a `key=value;` list. The dialog
scrolls, and its text escapes control characters and the invisible
characters that reorder text. `--trust-project` still trusts without
showing anything; its help now says so and what trusting allows.

Considered: a new piece of option metadata ("this option can load
code"), set by the ODBC adapter. It would have to travel through the
plugin protocol (ODBC ships as a plugin) and would still not cover a
plugin that doesn't set it; listing every setting covers every adapter
and plugin as it is.
