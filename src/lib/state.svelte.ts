// Application state shared by all components (Svelte 5 runes).

import { call, errorMessage } from "./ipc";
import type {
  CatalogEntry,
  ChartKind,
  ChartSuggestion,
  ColumnInfo,
  ConnectionConfig,
  Dialect,
  IndexInfo,
  RunOutcome,
  SchemaInfo,
  StatementResult,
  TableInfo,
  TableRef,
  Value,
} from "./types";
import { dialectOf } from "./types";
import { shortType } from "./sql";
import { defaultDatabase, defaultSchema } from "./tree";

// ---------------------------------------------------------------- grid edits

/** Pending changes to a result grid, keyed by source row index. */
export interface GridEdits {
  /** row -> column -> new value */
  updates: Record<number, Record<number, Value>>;
  /** New rows; `undefined` cells take the column default. */
  inserts: (Value | undefined)[][];
  deleted: Record<number, true>;
}

export function emptyEdits(): GridEdits {
  return { updates: {}, inserts: [], deleted: {} };
}

/** Drops all pending edits in place (the object is shared with the grid). */
export function clearEdits(e: GridEdits) {
  e.updates = {};
  e.inserts = [];
  e.deleted = {};
}

export function editCount(e: GridEdits): number {
  return Object.keys(e.updates).length + e.inserts.length + Object.keys(e.deleted).length;
}

// ---------------------------------------------------------------- tabs

export interface LogEntry {
  at: number;
  sql: string;
  message: string;
  ok: boolean;
}

interface BaseTab {
  id: string;
  connId: string;
  /** PostgreSQL database or MySQL default schema; "" = connection default. */
  database: string;
  title: string;
  running: boolean;
  error: string | null;
}

export interface ConsoleTab extends BaseTab {
  kind: "console";
  sql: string;
  results: StatementResult[];
  activeResult: number;
  log: LogEntry[];
  /** Results panel shows the log instead of a result grid. */
  showLog: boolean;
  edits: GridEdits[];
}

export interface TableTab extends BaseTab {
  kind: "table";
  table: TableRef;
  where: string;
  orderBy: string;
  page: number;
  pageSize: number;
  result: StatementResult | null;
  edits: GridEdits;
  /** Column to scroll to and select after loading (search everywhere). */
  focusColumn: string | null;
  /** Primary key columns, the default sort so rows stay put across edits. */
  pk: string[] | null;
}

/** A question in words, the SQL the AI wrote for it (editable) and its aggregation with a chart. */
export interface AskTab extends BaseTab {
  kind: "ask";
  question: string;
  sql: string;
  aggSql: string;
  explanation: string;
  /** Set when the AI found no tables for the question: what it looked for and where it would be. */
  notice: { missing: string; whereToLook: string } | null;
  chart: ChartSuggestion | null;
  /** Chart type picked by hand in the chart's switch. */
  chartOverride: ChartKind | null;
  /** Also send a few sample values of short text columns to the AI. */
  samples: boolean;
  /** Short line about the last answer: model, tables, time. */
  answerInfo: string;
  queryResult: StatementResult | null;
  aggResult: StatementResult | null;
  queryError: string | null;
  aggError: string | null;
  queryRunning: boolean;
  aggRunning: boolean;
}

export type Tab = ConsoleTab | TableTab | AskTab;

/** Unsubmitted grid changes a tab would lose on close. */
export function tabPendingCount(t: Tab): number {
  if (t.kind === "table") return editCount(t.edits);
  if (t.kind === "console") return t.edits.reduce((n, e) => n + editCount(e), 0);
  return 0;
}

// ---------------------------------------------------------------- explorer tree

export type NodeKind = "connection" | "database" | "schema" | "table" | "view" | "columns" | "column" | "indexes" | "index" | "info";

export interface TreeNode {
  key: string;
  kind: NodeKind;
  label: string;
  detail?: string;
  connId: string;
  database: string;
  schema?: string;
  table?: string;
  pk?: boolean;
  children: TreeNode[] | null;
  expanded: boolean;
  loading: boolean;
  error?: string;
}

// ---------------------------------------------------------------- modals

export type Modal =
  | { kind: "connection"; config: ConnectionConfig | null }
  | { kind: "search"; connId: string; database: string }
  | { kind: "history" }
  | { kind: "askContext" }
  | { kind: "shortcuts" }
  | { kind: "export"; connId: string; database: string; sql: string | null; table: TableRef | null }
  | { kind: "import"; connId: string; database: string; table: TableRef }
  | { kind: "submit"; tabId: string; resultIndex: number };

const STORAGE_KEY = "quietdb.tabs.v1";

let nextId = 1;
export function uid(prefix: string): string {
  return `${prefix}-${Date.now().toString(36)}-${(nextId++).toString(36)}`;
}

export function newAskTab(id: string, connId: string, database: string, title: string): AskTab {
  return {
    kind: "ask",
    id,
    connId,
    database,
    title,
    question: "",
    sql: "",
    aggSql: "",
    explanation: "",
    notice: null,
    chart: null,
    chartOverride: null,
    samples: true,
    answerInfo: "",
    queryResult: null,
    aggResult: null,
    queryError: null,
    aggError: null,
    queryRunning: false,
    aggRunning: false,
    running: false,
    error: null,
  };
}

class AppState {
  connections = $state<ConnectionConfig[]>([]);
  tabs = $state<Tab[]>([]);
  activeTabId = $state<string | null>(null);
  tree = $state<TreeNode[]>([]);
  /** Tree node with keyboard focus. */
  treeFocus = $state<string | null>(null);
  catalogs = $state<Record<string, CatalogEntry[]>>({});
  modal = $state<Modal | null>(null);
  status = $state<string>("");
  statusError = $state(false);

  activeTab = $derived(this.tabs.find((t) => t.id === this.activeTabId) ?? null);

  connection(id: string | undefined | null): ConnectionConfig | undefined {
    return this.connections.find((c) => c.id === id);
  }

  dialect(connId: string): Dialect {
    const c = this.connection(connId);
    return c ? dialectOf(c.engine) : "postgres";
  }

  private statusTimer: ReturnType<typeof setTimeout> | undefined;
  /** Error messages the status bar showed, oldest first, for the issue report. */
  private shownErrors: { at: number; text: string }[] = [];

  /** Shows a message in the status bar; it fades out on its own. */
  flash(message: string, error = false) {
    this.status = message;
    this.statusError = error;
    clearTimeout(this.statusTimer);
    this.statusTimer = setTimeout(() => (this.status = ""), error ? 10000 : 6000);
    if (error) {
      this.shownErrors.push({ at: Date.now(), text: message });
      if (this.shownErrors.length > 20) this.shownErrors.shift();
    }
  }

  /** What the window shows, for the issue report: tabs and the errors on them, never
   * console text or result rows. */
  windowState() {
    return {
      tabs: this.tabs.map((t) => ({
        kind: t.kind,
        title: t.title,
        connectionId: t.connId,
        database: t.database,
        running: t.running,
        error: t.kind === "ask" ? (t.error ?? t.queryError ?? t.aggError) : t.error,
      })),
      messages: this.shownErrors,
      userAgent: navigator.userAgent,
    };
  }

  /** Saves an issue report (recent problems with causes and timings, what is running, the
   * connections without passwords, the tabs) on this computer and opens it. */
  async reportIssue() {
    try {
      const r = await call<{ path: string; opened: boolean }>("report_create", {
        window: this.windowState(),
        utcOffsetMinutes: -new Date().getTimezoneOffset(),
        open: true,
      });
      // The status bar cuts long text, so an opened report is named by its file alone.
      const file = r.path.split(/[\\/]/).pop();
      this.flash(r.opened ? `Opened the issue report ${file}` : `Saved the issue report as ${r.path}`);
    } catch (e) {
      this.flash(`Could not save the issue report: ${errorMessage(e)}`, true);
    }
  }

  // -------------------------------------------------------------- connections

  /** Loads saved connections. Ones whose settings changed since the last load are refreshed like an edit made in the app. */
  async loadConnections() {
    const before = new Map(this.connections.map((c) => [c.id, JSON.stringify(c)]));
    this.connections = await call<ConnectionConfig[]>("connections_list");
    const changed = this.connections.filter((c) => before.has(c.id) && before.get(c.id) !== JSON.stringify(c));
    const existing = new Map(this.tree.map((n) => [n.connId, n]));
    this.tree = this.connections.map((c) => {
      const prev = existing.get(c.id);
      if (prev) {
        prev.label = c.name;
        return prev;
      }
      return {
        key: `c:${c.id}`,
        kind: "connection" as const,
        label: c.name,
        connId: c.id,
        database: "",
        children: null,
        expanded: false,
        loading: false,
      };
    });
    for (const c of changed) this.settingsChanged(c.id);
  }

  async saveConnection(config: ConnectionConfig, password: string | null): Promise<ConnectionConfig> {
    const saved = await call<ConnectionConfig>("connection_save", { config, password });
    // Remember the saved settings first so the reload below does not refresh twice.
    this.connections = this.connections.map((c) => (c.id === saved.id ? saved : c));
    await this.loadConnections();
    this.settingsChanged(saved.id);
    return saved;
  }

  /** Settings changed: drop the cached tree and catalog so they reload, and reload open
   * tables, since read-only and similar flags change what they allow. */
  private settingsChanged(id: string) {
    const node = this.tree.find((n) => n.connId === id);
    if (node) {
      node.children = null;
      node.expanded = false;
    }
    for (const k of Object.keys(this.catalogs)) if (k.startsWith(id + "|")) delete this.catalogs[k];
    for (const t of this.tabs) if (t.kind === "table" && t.connId === id && t.result) void this.loadTable(t);
  }

  async deleteConnection(id: string) {
    await call("connection_delete", { id });
    this.tabs = this.tabs.filter((t) => t.connId !== id);
    if (!this.tabs.some((t) => t.id === this.activeTabId)) this.activeTabId = this.tabs[0]?.id ?? null;
    this.tree = this.tree.filter((n) => n.connId !== id);
    await this.loadConnections();
    this.persist();
  }

  async disconnect(id: string) {
    await call("connection_close", { id });
    const node = this.tree.find((n) => n.connId === id);
    if (node) {
      node.children = null;
      node.expanded = false;
    }
    this.flash(`Disconnected ${this.connection(id)?.name ?? ""}`);
  }

  // -------------------------------------------------------------- tree

  async loadChildren(node: TreeNode, force = false) {
    if (node.children && !force) return;
    node.loading = true;
    node.error = undefined;
    try {
      node.children = await this.fetchChildren(node);
    } catch (e) {
      node.error = errorMessage(e);
      node.children = null;
    } finally {
      node.loading = false;
    }
  }

  private async fetchChildren(node: TreeNode): Promise<TreeNode[]> {
    const conn = this.connection(node.connId);
    if (!conn) return [];
    const base = { connId: node.connId, children: null, expanded: false, loading: false };
    switch (node.kind) {
      case "connection": {
        if (conn.engine === "mysql") return this.schemaNodes(node.connId, "");
        const r = await call<{ databases: string[]; default: string }>("databases", { connId: node.connId });
        return r.databases.map((d) => ({
          ...base,
          key: `${node.key}/d:${d}`,
          kind: "database" as const,
          label: d,
          detail: d === r.default && r.databases.length > 1 ? "default" : undefined,
          database: d,
        }));
      }
      case "database":
        return this.schemaNodes(node.connId, node.database);
      case "schema": {
        const tables = await call<TableInfo[]>("tables", { connId: node.connId, database: node.database, schema: node.schema });
        return tables
          .slice()
          .sort((a, b) => (a.kind === b.kind ? a.name.localeCompare(b.name) : a.kind === "table" ? -1 : 1))
          .map((t) => ({
            ...base,
            key: `${node.key}/t:${t.name}`,
            kind: t.kind,
            label: t.name,
            database: node.database,
            schema: node.schema,
            table: t.name,
          }));
      }
      case "table":
      case "view": {
        const cols = await call<ColumnInfo[]>("columns", {
          connId: node.connId,
          database: node.database,
          schema: node.schema,
          table: node.table,
        });
        const colNodes: TreeNode[] = cols.map((c) => ({
          ...base,
          key: `${node.key}/c:${c.name}`,
          kind: "column" as const,
          label: c.name,
          detail: `${shortType(c.typeName)}${c.nullable ? "" : " not null"}`,
          pk: c.pkPosition !== null,
          children: [],
          database: node.database,
          schema: node.schema,
          table: node.table,
        }));
        if (node.kind === "view") return colNodes;
        return [
          ...colNodes,
          {
            ...base,
            key: `${node.key}/indexes`,
            kind: "indexes" as const,
            label: "indexes",
            database: node.database,
            schema: node.schema,
            table: node.table,
          },
        ];
      }
      case "indexes": {
        const idx = await call<IndexInfo[]>("indexes", {
          connId: node.connId,
          database: node.database,
          schema: node.schema,
          table: node.table,
        });
        if (idx.length === 0) return [{ ...base, key: `${node.key}/none`, kind: "info", label: "no indexes", database: node.database, children: [] }];
        return idx.map((i) => ({
          ...base,
          key: `${node.key}/i:${i.name}`,
          kind: "index" as const,
          label: i.name,
          detail: `${i.primary ? "primary " : i.unique ? "unique " : ""}(${i.columns.join(", ")})`,
          pk: i.primary,
          children: [],
          database: node.database,
          schema: node.schema,
          table: node.table,
        }));
      }
      default:
        return [];
    }
  }

  private async schemaNodes(connId: string, database: string): Promise<TreeNode[]> {
    const conn = this.connection(connId)!;
    const schemas = await call<SchemaInfo[]>("schemas", { connId, database });
    return schemas
      .filter((s) => conn.showSystemSchemas || !s.system)
      .map((s) => ({
        key: `c:${connId}${database ? `/d:${database}` : ""}/s:${s.name}`,
        kind: "schema" as const,
        label: s.name,
        connId,
        database,
        schema: s.name,
        children: null,
        expanded: false,
        loading: false,
      }));
  }

  async toggle(node: TreeNode, open?: boolean) {
    const want = open ?? !node.expanded;
    if (want && (node.kind === "column" || node.kind === "index" || node.kind === "info")) return;
    node.expanded = want;
    if (!want) return;
    const fresh = node.children === null;
    await this.loadChildren(node);
    if (fresh && node.kind === "connection") await this.openDefaults(node);
  }

  async refresh(node: TreeNode) {
    if (node.kind === "column" || node.kind === "index" || node.kind === "info") return;
    node.expanded = true;
    await this.loadChildren(node, true);
    for (const k of Object.keys(this.catalogs)) if (k.startsWith(node.connId + "|")) delete this.catalogs[k];
    if (node.kind === "connection") await this.openDefaults(node);
  }

  /**
   * Once a connection's children load, opens its database (the configured or only one) and
   * default schema, and selects the schema, so its tables show without further clicks.
   * Later expand and collapse is left to the user: the loaded nodes keep their state until
   * the connection is closed, edited or refreshed.
   */
  private async openDefaults(connNode: TreeNode) {
    const conn = this.connection(connNode.connId);
    if (!conn || !connNode.children) return;
    let parent = connNode;
    if (conn.engine !== "mysql") {
      const db = defaultDatabase(connNode.children.map((c) => c.database), conn.database);
      const dbNode = connNode.children.find((c) => c.kind === "database" && c.database === db);
      if (!dbNode) return;
      await this.toggle(dbNode, true);
      parent = dbNode;
    }
    const schemas = parent.children?.filter((c) => c.kind === "schema") ?? [];
    const name = defaultSchema(schemas.map((s) => s.schema!), conn.engine, conn.database);
    const schemaNode = schemas.find((s) => s.schema === name);
    if (!schemaNode) return;
    await this.toggle(schemaNode, true);
    // Select the schema unless the user moved on or collapsed the connection meanwhile.
    if (connNode.expanded && parent.expanded && (this.treeFocus === null || this.treeFocus === connNode.key)) {
      this.treeFocus = schemaNode.key;
    }
  }

  /** Expands the tree down to a table (and optionally a column) and focuses it. */
  async reveal(connId: string, database: string, schema: string, table: string, column?: string) {
    const conn = this.connection(connId);
    if (!conn) return;
    let node = this.tree.find((n) => n.connId === connId);
    if (!node) return;
    await this.toggle(node, true);
    if (conn.engine !== "mysql") {
      const db = database || conn.database || node.children?.[0]?.database;
      const dbNode = node.children?.find((c) => c.database === db);
      if (!dbNode) return;
      node = dbNode;
      await this.toggle(node, true);
    }
    const schemaNode = node.children?.find((c) => c.schema === schema);
    if (!schemaNode) return;
    await this.toggle(schemaNode, true);
    const tableNode = schemaNode.children?.find((c) => c.table === table);
    if (!tableNode) return;
    let target = tableNode;
    if (column) {
      await this.toggle(tableNode, true);
      target = tableNode.children?.find((c) => c.kind === "column" && c.label === column) ?? tableNode;
    }
    this.treeFocus = target.key;
    requestAnimationFrame(() => {
      document.querySelector(`[data-key="${CSS.escape(target.key)}"]`)?.scrollIntoView({ block: "center" });
      (document.querySelector(".explorer") as HTMLElement | null)?.focus();
    });
  }

  // -------------------------------------------------------------- catalog

  catalogKey(connId: string, database: string) {
    return `${connId}|${database}`;
  }

  async catalog(connId: string, database: string, force = false): Promise<CatalogEntry[]> {
    const key = this.catalogKey(connId, database);
    if (!force && this.catalogs[key]) return this.catalogs[key];
    // MySQL catalogs span every schema, so one per connection is enough.
    const conn = this.connection(connId);
    const db = conn?.engine === "mysql" ? "" : database;
    const entries = await call<CatalogEntry[]>("catalog", { connId, database: db });
    this.catalogs[key] = entries;
    return entries;
  }

  // -------------------------------------------------------------- tabs

  openConsole(connId: string, database = "", sql = ""): ConsoleTab {
    const conn = this.connection(connId);
    const n = this.tabs.filter((t) => t.kind === "console" && t.connId === connId).length + 1;
    const tab: ConsoleTab = {
      kind: "console",
      id: uid("console"),
      connId,
      database: database || (conn?.engine === "mysql" ? conn.database : ""),
      title: `${conn?.name ?? "console"}${n > 1 ? ` (${n})` : ""}`,
      sql,
      results: [],
      activeResult: 0,
      log: [],
      showLog: false,
      edits: [],
      running: false,
      error: null,
    };
    this.tabs.push(tab);
    this.activeTabId = tab.id;
    this.persist();
    return this.tabs[this.tabs.length - 1] as ConsoleTab;
  }

  openAsk(connId: string, database = "", question = ""): AskTab {
    const conn = this.connection(connId);
    const n = this.tabs.filter((t) => t.kind === "ask" && t.connId === connId).length + 1;
    const tab = newAskTab(uid("ask"), connId, database || (conn?.engine === "mysql" ? conn.database : ""), `Ask · ${conn?.name ?? ""}${n > 1 ? ` (${n})` : ""}`);
    tab.question = question;
    this.tabs.push(tab);
    this.activeTabId = tab.id;
    this.persist();
    return this.tabs[this.tabs.length - 1] as AskTab;
  }

  /** Replaces an Ask tab, in place, by an ordinary console holding its query and result. */
  askToConsole(tab: AskTab): ConsoleTab {
    const i = this.tabs.findIndex((t) => t.id === tab.id);
    const conn = this.connection(tab.connId);
    const n = this.tabs.filter((t) => t.kind === "console" && t.connId === tab.connId).length + 1;
    const results = tab.queryResult ? [tab.queryResult] : [];
    const console: ConsoleTab = {
      kind: "console",
      id: uid("console"),
      connId: tab.connId,
      database: tab.database,
      title: `${conn?.name ?? "console"}${n > 1 ? ` (${n})` : ""}`,
      sql: tab.sql,
      results,
      activeResult: 0,
      log: [],
      showLog: false,
      edits: results.map(() => emptyEdits()),
      running: false,
      error: null,
    };
    void call("session_close", { sessionId: tab.id }).catch(() => {});
    void call("session_close", { sessionId: `${tab.id}:agg` }).catch(() => {});
    this.tabs.splice(i < 0 ? this.tabs.length : i, i < 0 ? 0 : 1, console);
    this.activeTabId = console.id;
    this.persist();
    return this.tabs.find((t) => t.id === console.id) as ConsoleTab;
  }

  openTable(connId: string, database: string, table: TableRef, focusColumn: string | null = null) {
    const existing = this.tabs.find(
      (t) => t.kind === "table" && t.connId === connId && t.database === database && t.table.schema === table.schema && t.table.table === table.table,
    ) as TableTab | undefined;
    if (existing) {
      this.activeTabId = existing.id;
      if (focusColumn) existing.focusColumn = focusColumn;
      return;
    }
    const tab: TableTab = {
      kind: "table",
      id: uid("table"),
      connId,
      database,
      title: table.table,
      table,
      where: "",
      orderBy: "",
      page: 0,
      pageSize: 500,
      result: null,
      edits: emptyEdits(),
      focusColumn,
      pk: null,
      running: false,
      error: null,
    };
    this.tabs.push(tab);
    this.activeTabId = tab.id;
    this.persist();
    void this.loadTable(this.tabs[this.tabs.length - 1] as TableTab);
  }

  closeTab(id: string) {
    const i = this.tabs.findIndex((t) => t.id === id);
    if (i < 0) return;
    const tab = this.tabs[i];
    void call("session_close", { sessionId: tab.id }).catch(() => {});
    if (tab.kind === "ask") void call("session_close", { sessionId: `${tab.id}:agg` }).catch(() => {});
    this.tabs.splice(i, 1);
    if (this.activeTabId === id) this.activeTabId = this.tabs[Math.min(i, this.tabs.length - 1)]?.id ?? null;
    this.persist();
  }

  /** Tabs with unsubmitted changes already warned about; closing them again within 4 s discards. */
  private confirmClose = new Set<string>();

  /** Closes the given tabs. One with unsubmitted changes stays open with a warning the first
   * time, and closes if asked again within 4 s. */
  requestClose(ids: string[]) {
    const tabs = this.tabs.filter((t) => ids.includes(t.id));
    const kept = tabs.filter((t) => tabPendingCount(t) > 0 && !this.confirmClose.has(t.id));
    for (const t of tabs) {
      if (kept.includes(t)) continue;
      this.confirmClose.delete(t.id);
      this.closeTab(t.id);
    }
    if (kept.length === 0) return;
    for (const t of kept) {
      this.confirmClose.add(t.id);
      setTimeout(() => this.confirmClose.delete(t.id), 4000);
    }
    const pending = tabPendingCount(kept[0]);
    this.flash(
      kept.length === 1
        ? `${kept[0].title} has ${pending} unsubmitted change${pending === 1 ? "" : "s"}. Close again to discard.`
        : `${kept.length} tabs have unsubmitted changes. Close again to discard.`,
      true,
    );
  }

  /** Closes every tab but this one, which becomes active. */
  closeOtherTabs(id: string) {
    this.activeTabId = id;
    this.requestClose(this.tabs.filter((t) => t.id !== id).map((t) => t.id));
  }

  closeAllTabs() {
    this.requestClose(this.tabs.map((t) => t.id));
  }

  cycleTab(delta: number) {
    if (this.tabs.length === 0) return;
    const i = this.tabs.findIndex((t) => t.id === this.activeTabId);
    this.activeTabId = this.tabs[(i + delta + this.tabs.length) % this.tabs.length].id;
  }

  tableSql(tab: TableTab): string {
    const d = this.dialect(tab.connId);
    const q = (s: string) => (d === "mysql" ? "`" + s.replace(/`/g, "``") + "`" : '"' + s.replace(/"/g, '""') + '"');
    let sql = `SELECT * FROM ${q(tab.table.schema)}.${q(tab.table.table)}`;
    if (tab.where.trim()) sql += ` WHERE ${tab.where.trim()}`;
    if (tab.orderBy.trim()) sql += ` ORDER BY ${tab.orderBy.trim()}`;
    else if (tab.pk?.length) sql += ` ORDER BY ${tab.pk.map(q).join(", ")}`;
    sql += ` LIMIT ${tab.pageSize}`;
    if (tab.page > 0) sql += ` OFFSET ${tab.page * tab.pageSize}`;
    return sql;
  }

  async loadTable(tab: TableTab) {
    tab.running = true;
    tab.error = null;
    try {
      if (tab.pk === null) {
        const cols = await call<ColumnInfo[]>("columns", {
          connId: tab.connId,
          database: tab.database,
          schema: tab.table.schema,
          table: tab.table.table,
        }).catch(() => [] as ColumnInfo[]);
        tab.pk = cols
          .filter((c) => c.pkPosition !== null)
          .sort((a, b) => a.pkPosition! - b.pkPosition!)
          .map((c) => c.name);
      }
      const out = await call<RunOutcome>("query_run", {
        connId: tab.connId,
        database: tab.database,
        sessionId: tab.id,
        sql: this.tableSql(tab),
        maxRows: tab.pageSize,
        tableHint: tab.table,
      });
      if (out.error) {
        tab.error = out.error.message;
      } else {
        tab.result = out.results[0] ?? null;
        tab.edits = emptyEdits();
      }
    } catch (e) {
      tab.error = errorMessage(e);
    } finally {
      tab.running = false;
    }
  }

  // -------------------------------------------------------------- persistence

  private persistTimer: ReturnType<typeof setTimeout> | undefined;

  /** Persists soon; for frequent changes such as typing in a console. */
  schedulePersist() {
    clearTimeout(this.persistTimer);
    this.persistTimer = setTimeout(() => this.persist(), 400);
  }

  persist() {
    clearTimeout(this.persistTimer);
    try {
      const data = {
        active: this.activeTabId,
        tabs: this.tabs.map((t) =>
          t.kind === "ask"
            ? {
                kind: t.kind,
                id: t.id,
                connId: t.connId,
                database: t.database,
                title: t.title,
                question: t.question,
                sql: t.sql,
                aggSql: t.aggSql,
                explanation: t.explanation,
                notice: t.notice,
                chart: t.chart,
                chartOverride: t.chartOverride,
                samples: t.samples,
                answerInfo: t.answerInfo,
              }
            : t.kind === "console"
            ? { kind: t.kind, id: t.id, connId: t.connId, database: t.database, title: t.title, sql: t.sql }
            : { kind: t.kind, id: t.id, connId: t.connId, database: t.database, title: t.title, table: t.table, where: t.where, orderBy: t.orderBy },
        ),
      };
      localStorage.setItem(STORAGE_KEY, JSON.stringify(data));
    } catch {
      // storage unavailable: tabs simply are not restored
    }
  }

  restore() {
    let data: { active: string | null; tabs: Record<string, unknown>[] } | null = null;
    try {
      data = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    } catch {
      data = null;
    }
    if (!data || this.tabs.length > 0) return;
    const seen = new Set<string>();
    for (const t of data.tabs) {
      if (!this.connection(t.connId as string) || seen.has(t.id as string)) continue;
      seen.add(t.id as string);
      if (t.kind === "console") {
        this.tabs.push({
          kind: "console",
          id: t.id as string,
          connId: t.connId as string,
          database: (t.database as string) ?? "",
          title: t.title as string,
          sql: (t.sql as string) ?? "",
          results: [],
          activeResult: 0,
          log: [],
          showLog: false,
          edits: [],
          running: false,
          error: null,
        });
      } else if (t.kind === "ask") {
        const tab = newAskTab(t.id as string, t.connId as string, (t.database as string) ?? "", t.title as string);
        tab.question = (t.question as string) ?? "";
        tab.sql = (t.sql as string) ?? "";
        tab.aggSql = (t.aggSql as string) ?? "";
        tab.explanation = (t.explanation as string) ?? "";
        tab.notice = (t.notice as AskTab["notice"]) ?? null;
        tab.chart = (t.chart as ChartSuggestion | null) ?? null;
        tab.chartOverride = (t.chartOverride as ChartKind | null) ?? null;
        tab.samples = t.samples !== false;
        tab.answerInfo = (t.answerInfo as string) ?? "";
        this.tabs.push(tab);
      } else if (t.kind === "table") {
        this.tabs.push({
          kind: "table",
          id: t.id as string,
          connId: t.connId as string,
          database: (t.database as string) ?? "",
          title: t.title as string,
          table: t.table as TableRef,
          where: (t.where as string) ?? "",
          orderBy: (t.orderBy as string) ?? "",
          page: 0,
          pageSize: 500,
          result: null,
          edits: emptyEdits(),
          focusColumn: null,
          pk: null,
          running: false,
          error: null,
        });
      }
    }
    this.activeTabId = this.tabs.find((t) => t.id === data!.active)?.id ?? this.tabs[0]?.id ?? null;
  }
}

export const app = new AppState();
