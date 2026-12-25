import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ConnectionConfig } from "./types";

let stored: ConnectionConfig[] = [];
vi.mock("./ipc", () => ({
  call: vi.fn(async (cmd: string) => {
    if (cmd === "connections_list") return structuredClone(stored);
    if (cmd === "session_close") return null;
    throw new Error(`unexpected call ${cmd}`);
  }),
  errorMessage: (e: unknown) => String(e),
}));

const { app } = await import("./state.svelte");
const { call } = await import("./ipc");

function conn(id: string, readOnly: boolean): ConnectionConfig {
  return {
    id,
    name: id,
    engine: "postgres",
    host: id,
    port: 26257,
    user: "postgres",
    database: "db",
    sslMode: "disable",
    readOnly,
    color: null,
    showSystemSchemas: false,
    showAllDatabases: false,
  };
}

describe("loadConnections", () => {
  beforeEach(() => {
    app.connections = [];
    app.tree = [];
  });

  it("refreshes connections changed outside the app and keeps the rest", async () => {
    stored = [conn("a", false), conn("b", false)];
    await app.loadConnections();
    for (const n of app.tree) {
      n.children = [];
      n.expanded = true;
    }

    stored = [conn("a", true), conn("b", false), conn("c", true)];
    await app.loadConnections();

    expect(app.tree.map((n) => n.connId)).toEqual(["a", "b", "c"]);
    const [a, b] = app.tree;
    expect(a.children).toBeNull();
    expect(a.expanded).toBe(false);
    expect(b.children).toEqual([]);
    expect(b.expanded).toBe(true);
    expect(app.connection("a")?.readOnly).toBe(true);
  });
});

describe("askToConsole", () => {
  // Intent (captain feedback): an Ask tab can be turned into a regular query tab
  // that keeps the current query and its result.
  it("replaces the Ask tab in place by a console with its query and result", async () => {
    stored = [conn("a", false)];
    app.tabs = [];
    await app.loadConnections();
    app.openConsole("a");
    const ask = app.openAsk("a", "db");
    app.openConsole("a");
    ask.sql = "SELECT 1 AS one";
    ask.aggSql = "SELECT count(*) FROM t";
    ask.queryResult = { sql: ask.sql, columns: [{ name: "one", typeName: "int8", kind: "number" }], rows: [["1"]], truncated: false, affected: null, elapsedMs: 3, rerunnable: true };

    const c = app.askToConsole(ask);

    expect(app.tabs.map((t) => t.kind)).toEqual(["console", "console", "console"]);
    expect(app.tabs.some((t) => t.id === ask.id)).toBe(false);
    expect(app.tabs[1]).toBe(c);
    expect(c).toMatchObject({ connId: "a", database: "db", sql: "SELECT 1 AS one" });
    expect(c.results).toEqual([ask.queryResult]);
    expect(c.edits).toHaveLength(1);
    expect(app.activeTabId).toBe(c.id);
  });
});

describe("closing several tabs", () => {
  // Intent (captain ask): tabs offer "Close other tabs" and "Close all tabs" beside the single
  // close, and a tab with unsubmitted changes is kept the way the single close keeps it.

  beforeEach(async () => {
    stored = [conn("a", false)];
    app.tabs = [];
    app.activeTabId = null;
    await app.loadConnections();
  });

  function closedSessions(): string[] {
    return vi
      .mocked(call)
      .mock.calls.map(([cmd, args]) => `${cmd} ${(args as { sessionId: string }).sessionId}`);
  }

  it("Close other tabs closes every tab but the chosen one, which becomes active", () => {
    const first = app.openConsole("a", "db", "SELECT count(*) FROM shop.orders;");
    const ask = app.openAsk("a", "db", "orders per day last week");
    const last = app.openConsole("a", "db", "SELECT * FROM shop.customers LIMIT 10;");
    vi.mocked(call).mockClear();

    app.closeOtherTabs(ask.id);

    expect(app.tabs.map((t) => t.id)).toEqual([ask.id]);
    expect(app.activeTabId).toBe(ask.id);
    // Only the closed tabs' own sessions end; the connection and the kept tab's session stay.
    expect(closedSessions()).toEqual([`session_close ${first.id}`, `session_close ${last.id}`]);
  });

  it("Close all tabs closes every tab", () => {
    const console = app.openConsole("a", "db", "SELECT now();");
    const ask = app.openAsk("a", "db", "top shops by orders");
    vi.mocked(call).mockClear();

    app.closeAllTabs();

    expect(app.tabs).toEqual([]);
    expect(app.activeTabId).toBeNull();
    expect(closedSessions()).toEqual([`session_close ${console.id}`, `session_close ${ask.id}`, `session_close ${ask.id}:agg`]);
  });

  it("keeps tabs with unsubmitted changes open until they are closed again", () => {
    const keep = app.openConsole("a", "db", "SELECT 1;");
    const edited = app.openConsole("a", "db", "SELECT id, status FROM shop.orders LIMIT 5;");
    const clean = app.openConsole("a", "db", "SELECT 2;");
    const editedToo = app.openConsole("a", "db", "SELECT id, email FROM shop.customers LIMIT 5;");
    edited.edits = [{ updates: { 0: { 1: "shipped" } }, inserts: [], deleted: {} }];
    editedToo.edits = [{ updates: {}, inserts: [], deleted: { 2: true } }];

    app.closeOtherTabs(keep.id);

    expect(app.tabs.map((t) => t.id)).toEqual([keep.id, edited.id, editedToo.id]);
    expect(app.tabs.some((t) => t.id === clean.id)).toBe(false);
    expect(app.status).toBe("2 tabs have unsubmitted changes. Close again to discard.");
    expect(app.statusError).toBe(true);

    app.closeOtherTabs(keep.id);

    expect(app.tabs.map((t) => t.id)).toEqual([keep.id]);
  });
});

describe("windowState", () => {
  // Intent (brief): the issue report lists the open tabs and the errors they show, but never
  // query result rows; console text stays out too, since the server log already masks it.
  it("lists each tab with the error it shows, without its SQL or rows", async () => {
    stored = [conn("a", false)];
    app.tabs = [];
    await app.loadConnections();
    const c = app.openConsole("a", "db", "select email from people");
    c.results = [{ sql: c.sql, columns: [{ name: "email", typeName: "text", kind: "text" }], rows: [["ann@example.com"]], truncated: false, affected: null, elapsedMs: 4, rerunnable: true }];
    c.error = 'ERROR: relation "people" does not exist';
    const ask = app.openAsk("a", "db");
    ask.queryError = "The query ran longer than 30 seconds and was stopped.";

    const w = app.windowState();

    expect(w.tabs).toEqual([
      { kind: "console", title: c.title, connectionId: "a", database: "db", running: false, error: 'ERROR: relation "people" does not exist' },
      { kind: "ask", title: ask.title, connectionId: "a", database: "db", running: false, error: "The query ran longer than 30 seconds and was stopped." },
    ]);
    const sent = JSON.stringify(w);
    expect(sent).not.toContain("ann@example.com");
    expect(sent).not.toContain("select email");
  });
});
