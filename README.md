# QuietDB

A lean, quiet database client for macOS: PostgreSQL, CockroachDB and MySQL, with the core
DataGrip loop (find a table or column, look at data, edit it safely, copy it, export and load
it) and nothing else. It starts in about half a second, ships as a ~6 MB app, and has no
telemetry, update checks or notifications.

## Install

Download the latest `.dmg` from the [Releases](../../releases) page, open it and drag QuietDB
to Applications. The app is ad-hoc signed, not notarized, so macOS blocks the first launch:
open **System Settings → Privacy & Security**, find the message about QuietDB and press
**Open Anyway**. Later launches open normally. To build from source instead, see below.

## Privacy

QuietDB has no telemetry, no update checks and no notifications, and it never sends your data
anywhere on its own. Passwords stay in the macOS Keychain. The only network traffic is to the
databases you connect to and, if you use the Ask tab, to Claude through your own Claude Code
sign-in. Each question sends Claude the question, the context note, the server version, the
table and column names of the open database (and optionally a few sample values), the name,
engine and database of every saved connection, your current query and its edited text, and
the SQL error text when a query failed. Passwords are never sent.

## Features

- **Connections**: add, edit, test and delete. Passwords live in the macOS Keychain, never in
  files. Each connection can be **read-only** (writes, grid edits and imports are refused, and
  the server session itself is read-only) and carries a **color tag** shown on its tabs,
  explorer node and status bar (red for production, for example).
- **Explorer**: databases, schemas, tables, views, columns with types, primary keys and
  indexes. Opening a connection goes straight to the tables of its database's default schema
  (`public`; MySQL: the configured database). Loads lazily, refreshes per node (`⌘R`), and
  works from the keyboard. When a
  connection names a database (MySQL: default schema), the explorer, search, completion and
  the console's database picker show only that one, unless **Show all databases** is on.
- **Search everywhere** (`⌘O`): fuzzy search over every table and column of the connection.
  `↩` opens the table with the column selected; `⌘↩` reveals it in the explorer.
- **Consoles**: SQL highlighting, completion of schemas, tables and columns (alias-aware),
  run the statement under the cursor or the selection (`⌘↩`), run the whole script (`⇧⌘↩`),
  cancel (`⌘.`), several tabs, and query history (`⌘Y`). Console text survives restarts.
  Each console keeps its own session, so `BEGIN … COMMIT` spans runs.
- **Ask tab** (`⇧⌘A`): type a question in plain words. Claude (through your Claude Code
  sign-in, `claude` must be installed) writes a SQL query and an aggregation query, each
  editable, runs both read-only (30 s limit, 500 rows), and suggests a bar, line or number
  chart. It sees table and column names plus a few sample values of short, non-personal text
  columns (untick "sample values" to send names only). If the open database lacks the tables
  the question is about, it says what it looked for and which connection would hold it. "Make
  regular tab" turns the Ask tab into an ordinary console with the query and its result. The
  box also takes SQL: a valid read query runs as written, one with a mistake gets a suggested
  fix (shown, not run), and anything else is treated as a question. The
  context note (`shop.md`, editable via Context) is sent with every question.
- **Results grid**: virtualized rows and columns, sort, filter, resize (double-click an edge to
  fit). Table tabs page through data with server-side `WHERE` / `ORDER BY`, ordered by primary
  key by default.
- **Editing**: edit cells inline, set NULL (`⌥⌘N`), add (`⌘N`) and delete (`⌘⌫`) rows, then
  `⌘↩` shows the exact SQL that will run. Submitting runs it in one transaction. Every
  statement must hit exactly one row or everything rolls back. Results without a primary key,
  views, joins, computed and binary columns, and read-only connections cannot be edited, and
  the grid says why.
- **Copy** (`⌘C`, `⇧⌘C` for formats): TSV, CSV, JSON, SQL INSERT and Markdown table.
- **Export** (`⇧⌘E`): a query or a whole table to CSV, JSON or SQL INSERT, streamed straight
  to disk (constant memory; 5M rows exported with ~16 MB RSS). Cancelling leaves no partial
  file.
- **Import CSV** into an existing table: preview with column mapping (auto-matched by name),
  batch inserts in one transaction, then a report of rows loaded and each failing line.
  Choose to roll back on the first bad row or skip bad rows and load the rest.
- **Diagnostics**: when a query, listing, export, import or connection test fails, the
  diagnostic log records the stage it failed at (before contacting the server, connecting or
  running), the cause in plain words, a next step, how long it took and how much of that was
  connecting, and connections that dropped on the way. Failed queries show the same cause and
  next step in query history. **Report issue** in the status bar saves one text file with
  recent problems, what is still running and for how long, the connections (without
  passwords), the open tabs and their errors, and recent queries, then opens it. Nothing is
  sent anywhere; passwords, tokens and URL credentials are masked, and query results are never
  written.
- Light and dark themes follow macOS. `⇧⌘/` lists every shortcut.

## Build from source

Requirements: macOS 12+, [mise](https://mise.jdx.dev) (pins Rust and Node via `mise.toml`), and
Xcode command line tools.

```sh
make setup      # install the pinned Rust and Node, then npm dependencies
make install    # build the release app and copy it to ~/Applications/QuietDB.app
```

The app is ad-hoc signed. After installing a rebuilt version, macOS may ask once whether
QuietDB may read its Keychain items: choose **Always Allow**.

## Build and run

| Command               | What it does                                                         |
| --------------------- | -------------------------------------------------------------------- |
| `make dev`            | Run the desktop app with hot reload.                                 |
| `make app`            | Build `target/release/bundle/macos/QuietDB.app`.                      |
| `make dev-browser`    | Run the UI in a browser at http://localhost:1420 (see below).        |
| `make db-up`          | Start throwaway PostgreSQL, MySQL and CockroachDB containers.        |
| `make db-seed`        | Load the sample `shop` schema (50k orders) into all three.           |
| `make db-down`        | Stop the containers.                                                 |
| `make test`           | Rust and TypeScript unit tests, plus type checks.                    |
| `make test-db`        | Integration tests against fresh containers, stopped afterwards.      |
| `make lint`           | `cargo fmt --check`, `clippy -D warnings`, `svelte-check`.           |

The local databases listen on 55432 (PostgreSQL, user `postgres`), 53306 (MySQL, user `root`)
and 56257 (CockroachDB, user `root`, insecure). The password for PostgreSQL and MySQL is
`secret`. They need Docker (Colima works).

## Layout

```
crates/quietdb-core     Drivers, SQL generation, export/import, Keychain store and the
                       command API (all logic and all Rust tests live here)
crates/quietdb-bridge   Dev-only HTTP server exposing the same API to a browser
src-tauri              The desktop shell: one IPC command that forwards to the core
src                    Svelte 5 + TypeScript UI (CodeMirror 6 editor, custom grid)
dev/seed               Sample data
scripts/dev-dbs.sh     Throwaway database containers
```

Every UI action is a named command with JSON arguments handled by `App::dispatch` in
`crates/quietdb-core/src/api.rs`. The desktop app reaches it over Tauri IPC. In
`make dev-browser`, the bridge serves it over HTTP so the identical UI runs in a normal
browser for quick iteration and browser-driven checks. The bridge uses its own data
directory and Keychain service, so it never touches the app's connections.

### Adding an engine

Drivers implement the `DbSession` trait in `crates/quietdb-core/src/driver/mod.rs`: run a
statement, stream rows, introspect, and report column origins. To add an engine (Snowflake is
next), add an `Engine` variant, implement `DbSession`, and wire it in `driver::connect`.
Dialect quoting lives in `dialect.rs`.

## Contributing

Contributions are welcome: bug reports, fixes, new engines and documentation. Read [CONTRIBUTING.md](CONTRIBUTING.md) first, and open an issue before starting a large change. Every pull request to `main` needs an approving review from the maintainer before it merges, and participation follows the [Code of Conduct](CODE_OF_CONDUCT.md). Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## Data

Connections (without passwords), query history (`history.jsonl`), the diagnostic log
(`log.jsonl`, newest 2000 entries) and saved issue reports (`reports/`) are stored in
`~/Library/Application Support/dev.quietdb.desktop/`. Passwords are generic-password items
in the login Keychain under the service `dev.quietdb.desktop`. The Ask tab's context note is
`context/shop.md` in the same folder (shipped default: `context/shop.md`).
