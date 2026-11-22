# Milestone 24 — a connection to itself

Goal: opening a connection always ends. Found when a test run stood
still for hours on three sockets each connected to itself (2026-11-22).

| # | Task | Status |
|---|---|---|
| 24.1 | The wait for a port (SSH tunnel, `run_before`) doesn't take a connection to itself for an open port | Done |
| 24.2 | Postgres and MySQL: opening a connection has a limit on its time | Done |

## What happens

A connection to a local port that nothing listens on is refused. Except
that the system has to give the connection a port of its own, takes it
from a range, and may take the very port being connected to: TCP then
connects the socket to itself. "Connected", and whatever is written comes
back to be read.

Measured, not assumed:

| System | Where | How often |
|---|---|---|
| macOS 15 | IPv6 only (`::1`); on IPv4 the system refuses | once in 16,384 connections: the ports 49152 to 65535 are handed out in order |
| Linux 7.0 | IPv4 and IPv6, even ports of 32768 to 60999 | once in 200,000 tries on each of two ports |

So the usual case is `localhost` on a Mac with a server published on IPv4
only, as Docker does, on a port of 49152 or higher: `localhost` is `::1`
first, nothing listens there, and one connection in 16,384 gets itself
where the others are refused and go on to `127.0.0.1`. A server that is
not running at all is the other case.

What the drivers then do:

- **Postgres** reads its own greeting back as the start of a long answer
  and waits for the rest (seen: nine hours). The driver's
  `connect_timeout` is over by then: it ends with the TCP connection.
- **MySQL**: the server speaks first, so the driver waits for a greeting
  that nobody sends. It has no limit on connecting at all.
- **SQL Server** already gives up after 15 seconds (connecting, and
  again logging in). **ClickHouse** reads its own HTTP request back as an
  answer, which is an error at once. Nothing to do in either.

## 24.1 The wait for a port

`tunnel.rs` asks "does this port take connections yet" in two places: the
local end of an SSH tunnel, and the address a `run_before` command is to
open. A connection to itself answered yes. Now a connection counts only
when its two ends differ.

For the tunnel's own port this is a precaution: it is asked on
`127.0.0.1`, where macOS refuses such a connection, and it is a port the
system chose for a listener, which Linux did not hand out to an outgoing
connection in 200,000 tries (those it chose were odd, those it handed
out even). The `run_before` address is whatever the connection names,
`localhost` included.

Test: a socket connected to its own address (on `::1`, or `127.0.0.1`
where that is allowed) is told apart from one a listener took; a port is
open while somebody listens and not after.

## 24.2 A limit on opening a connection

Both adapters give up 30 seconds after they began to open a connection,
with `host:port: no answer within 30 seconds`. That covers the connection
to itself and, more often, a port that is open but is not the database's,
or a forwarder with nothing behind it. It holds for every connection the
adapter opens: the session, a reconnect, MySQL's side connection and its
`KILL QUERY`.

- 30 seconds for everything (name lookup, TCP, TLS, login). Postgres'
  10 seconds per address for the TCP connection stay as they are and are
  reached first when a host doesn't answer.
- With MySQL's `tls=prefer` the limit is not one of the failures after
  which plain text is tried.

Tests, without a server: a listener that sends back what it gets
(Postgres) and one that says nothing (MySQL) are given up on, with a
limit of 300 ms passed in, and the error names the address. Each fails
when the limit is taken out ("waited for …" after 20 seconds, not a test
that never ends).

Checked once by hand, on macOS, not kept as a test (30 seconds, and it
depends on the ports being handed out in order): the real adapters asked
for `[::1]` and a free port, again and again. The 16,335th connection of
the Postgres adapter and the 16,334th of the MySQL adapter were not
refused; both ended after 30.0 seconds with `::1:<port>: no answer within
30 seconds`. Before, that is the connection that never ended.

## Not done

- **Telling it apart at once**, and going on to the next address as if
  refused, needs the socket, which the drivers open themselves.
  tokio-postgres can be given one (`connect_raw`), at the price of doing
  ourselves what it does around it (addresses in turn, keep-alive, the
  connection a cancel opens); mysql_async can't. Not worth it for
  something this rare: the limit turns "for ever" into an error, and the
  next try works.
- **Holding the port** so the system can't hand it out (a socket bound to
  it, not listening) was tried: on macOS a connection to such a port is
  not refused but left unanswered, which would make every connection
  through `localhost` wait for its time limit.
- **A Postgres cancel** opens a connection of its own; one to itself
  takes the cancel request and nobody acts on it. No wait, and a second
  cancel gets through.
- **ODBC and plugins** connect in code that isn't ours.
