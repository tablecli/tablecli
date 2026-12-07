# Release 0.2.2

Two things before the next version, then the version itself: Linux
binaries that run on older distributions, which 0.2.0 and 0.2.1 left
out, and a fault on MySQL that a row limit causes. A patch: nothing a
0.2.1 user has needs changing.

| # | Step | Status |
|---|---|---|
| 1 | Linux binaries built against glibc 2.28: a trial run | Done |
| 2 | Linux binaries built against glibc 2.28: on `main` | Done |
| 3 | MySQL: a row limit leaves `ROW_COUNT()` and the warnings alone | Done |
| 4 | Set the version, with its release notes | Done |
| 5 | Tag, and watch the release build | Done |
| 6 | Check what was published | Done |
| 7 | Say that it is out | Done |

## 1. Linux binaries built against glibc 2.28: a trial run

The Linux binaries are built on Ubuntu 22.04, so the installer asks for
glibc 2.35 and refuses anything older, and the DuckDB plugin needs the
C++ library of GCC 12. That leaves out RHEL, Rocky and AlmaLinux 8 and
9, Amazon Linux 2023, Debian 11 and Ubuntu 20.04: servers, where a
terminal program is most at home.

Both Linux targets are built inside the `manylinux_2_28` images
(AlmaLinux 8, GCC 14 with the system's older C++ library), as DuckDB's
own Linux binaries are. In `dist-workspace.toml` each Linux runner gets
a `container`; `release.yml` already runs a job in its container when
it has one. The installer takes its minimum from the machine that built
the binary, so it follows to 2.28 without a setting.

This changes how a release is built, so it is tried before it is
trusted: a draft pull request with the change and `pr-run-mode =
"upload"`, which builds every archive and publishes nothing.

Done when, from the archives that run uploads:

- the highest versions the two binaries ask for are at most
  `GLIBC_2.28` and the C++ library of GCC 8 (`GLIBCXX_3.4.25`), on
  x86_64 and arm64;
- `tablecli --version`, SQL piped in against a SQLite file, and a query
  on a DuckDB file through the plugin run in containers of Rocky Linux 8
  and 9, Amazon Linux 2023, Debian 11 and Ubuntu 20.04, on both
  architectures, and still on Ubuntu 22.04 and 24.04;
- the installer script checks for glibc 2.28;
- the macOS and Windows jobs build as before.

Still left out, and said so in the README: Amazon Linux 2 (glibc 2.26),
Ubuntu 18.04, CentOS 7. Going below 2.28 means leaving the workflow
`dist` generates.

Done on 2026-12-07, in a draft pull request (#1) whose release run
built all five targets and both installers and published nothing. From
the archives it uploaded, on x86_64 and arm64:

- `tablecli` asks for `GLIBC_2.28` at most; `tablecli-duckdb` for
  `GLIBC_2.28`, `GLIBCXX_3.4.22` and `CXXABI_1.3.11`, older than the
  target;
- the version, SQL piped in against a SQLite file and a query on a
  DuckDB file through the plugin ran in containers of Rocky Linux 8.10
  and 9.9, Amazon Linux 2023, Debian 11, Ubuntu 20.04, 22.04 and 24.04:
  fourteen runs, all right;
- the installer script checks for glibc 2.28 on both architectures;
- the macOS and Windows jobs built as before.

The same steps with the published 0.2.1 (arm64) fail where they should:
on Rocky Linux 8 the binary does not start (`GLIBC_2.29` to `2.34` not
found), and on Rocky Linux 9 it starts but the DuckDB plugin does not
load. The Linux jobs took 28 minutes (x86_64) and 20 (arm64), about
four more than on the runner itself.

## 2. Linux binaries built against glibc 2.28: on `main`

The same change with `pr-run-mode` back at `"plan"`, the README's line
on which Linux it runs on, and the changelog entry. The pull request is
closed, not merged: it carried the trial's setting.

Done on 2026-12-07: `dist-workspace.toml` on `main` differs from what
was tried only by `pr-run-mode`, and `dist generate --check` finds
`release.yml` as it should be.

## 3. MySQL: a row limit leaves `ROW_COUNT()` and the warnings alone

With a row limit (the default), the MySQL adapter sets the session's
`sql_select_limit` before a statement whose cap differs from the last
one (ADR 0019). That `SET` is a statement of its own: it resets
`ROW_COUNT()` to 0 and, on MySQL, clears the warnings. So after an
`UPDATE`, the user's `SHOW WARNINGS` can list nothing (it runs without
a cap, and the read before the update had one), and `SELECT
ROW_COUNT()` can say 0.

Statements that ask about the statement before them run at the
session's current cap, whatever it is, with no `SET` before them:
`SHOW WARNINGS`, `SHOW ERRORS` (and their `COUNT(*)` forms), `GET
DIAGNOSTICS`, and a read of `ROW_COUNT()`, `FOUND_ROWS()`,
`@@warning_count` or `@@error_count`. The cap has no effect on any of
them (one row, or a `SHOW`).

Done when: on MySQL 8.4 and MariaDB 11, with a row limit, an `UPDATE`
that warns is followed by a `SHOW WARNINGS` that lists its warnings and
a `SELECT ROW_COUNT()` that gives its count, whatever ran before the
update (a capped read, a statement that lifted the cap, nothing); tests
on both servers fail without the change; ADR 0019 says so.

Done: the diagnostic statements and a `SET` or `DO` that reads the
counts (`SET @n = ROW_COUNT()`, which the plan didn't list) never get a
`SET` before them. A read of `ROW_COUNT()`, `@@warning_count` or
`@@error_count` keeps the session's cap when it cuts no row its own
wouldn't (none, or a higher one); that is not "whatever it is" as
planned, because a read under a lower cap would lose rows. Found by
trying it: `FOUND_ROWS()` is left as it was by a `SET` on both servers,
so it needed nothing; MariaDB keeps the warnings across a `SET`, and
only `ROW_COUNT()` (also in `GET DIAGNOSTICS`) was wrong there; and the
cap does cut some `SHOW` statements (`SHOW TABLES`), against what ADR
0019 said, so only the diagnostic ones are left at the session's cap.
`with_a_row_limit_the_diagnostics_still_answer_about_the_edit` in the
adapter's `tests/warnings.rs` fails without the change on both servers
(8 of its 18 cases on MySQL 8.4, 4 on MariaDB 11), and CI's MariaDB run
now includes that file.

## 4 to 7. The version, the tag, the checks, the record

As for 0.2.1 ([release-0.2.1.md](release-0.2.1.md)). The tag is pushed
when the project's author asks for the release. The check of what was
published adds the installer in Rocky Linux 8 and Debian 11 containers.

Done on 2026-12-07. CI was green on the version commit, the tag was
pushed, and every job of the release build passed the first time, the
Linux ones in their containers. Checked from what was published:

- the README's installer command in fresh containers of Rocky Linux 8,
  Debian 11 and Ubuntu 22.04, x86_64 and arm64: it installs a `tablecli`
  that says 0.2.2, runs SQL piped in against a SQLite file and a query
  on a DuckDB file through the plugin. The installer script checks for
  glibc 2.28. (Debian 11's own archive no longer serves some packages a
  bare image needs for the installer, `curl` and `xz`; they were
  installed from its main archive for the check.)
- the macOS archive (Apple silicon), from a scratch directory with
  settings of its own, against a MySQL 8.4 server with a row limit:
  after a read and an `UPDATE` that warns, `SHOW WARNINGS` lists the
  five warnings and `SELECT ROW_COUNT(), @@warning_count` gives 5 and 5;
  a DuckDB file opens through the plugin beside it.
- the Homebrew formula is at 0.2.2 with the four checksums of the
  release's archives, and `releases/latest` points at 0.2.2.

The Windows archive and the macOS one for Intel were built and
published but not run.

## Not in this release

- New features: this release is the two fixes above.
