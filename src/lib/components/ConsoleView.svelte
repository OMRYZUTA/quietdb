<script lang="ts">
  import { onMount, tick } from "svelte";
  import { call, errorMessage } from "../ipc";
  import { applyLocally, toRowEdits } from "../grid";
  import { keyLabel } from "../sql";
  import { app, editCount, emptyEdits, type ConsoleTab } from "../state.svelte";
  import type { CatalogEntry, RunOutcome, StatementResult } from "../types";
  import Icon from "./Icon.svelte";
  import ResultPane from "./ResultPane.svelte";
  import SqlEditor from "./SqlEditor.svelte";
  import SubmitDialog from "./SubmitDialog.svelte";

  let { tab }: { tab: ConsoleTab } = $props();

  const MAX_ROWS = 500;
  let editor = $state<SqlEditor | null>(null);
  let pane = $state<ResultPane | null>(null);
  let split = $state(0.45);
  let catalog = $state<CatalogEntry[]>([]);
  let databases = $state<string[]>([]);
  let submitting = $state<number | null>(null);
  let maxRows = $state<Record<number, number>>({});

  const conn = $derived(app.connection(tab.connId));
  const dialect = $derived(app.dialect(tab.connId));
  const result = $derived(tab.results[tab.activeResult] as StatementResult | undefined);

  // Keep the console text across restarts.
  $effect(() => {
    void tab.sql;
    app.schedulePersist();
  });

  onMount(() => {
    void loadCatalog();
    void loadDatabases();
    tick().then(() => editor?.focus());
  });

  async function loadCatalog() {
    try {
      catalog = await app.catalog(tab.connId, tab.database);
    } catch {
      catalog = [];
    }
  }

  async function loadDatabases() {
    try {
      if (conn?.engine === "mysql") {
        const s = await call<{ name: string; system: boolean }[]>("schemas", { connId: tab.connId });
        databases = s.filter((x) => !x.system || conn.showSystemSchemas).map((x) => x.name);
      } else {
        const r = await call<{ databases: string[]; default: string }>("databases", { connId: tab.connId });
        databases = r.databases;
        if (!tab.database) tab.database = r.default || r.databases[0] || "";
      }
    } catch {
      databases = [];
    }
  }

  function changeDatabase(db: string) {
    tab.database = db;
    app.persist();
    void loadCatalog();
  }

  function log(sql: string, message: string, ok: boolean) {
    tab.log.push({ at: Date.now(), sql, message, ok });
    if (tab.log.length > 500) tab.log.splice(0, tab.log.length - 500);
  }

  function describe(r: StatementResult): string {
    if (r.columns.length > 0) {
      return `${r.rows.length.toLocaleString()} row${r.rows.length === 1 ? "" : "s"}${r.truncated ? " (more available)" : ""} in ${r.elapsedMs} ms`;
    }
    return `${(r.affected ?? 0).toLocaleString()} row${r.affected === 1 ? "" : "s"} affected in ${r.elapsedMs} ms`;
  }

  async function execute(sql: string) {
    if (tab.running) return;
    const pending = tab.edits.reduce((n, e) => n + editCount(e), 0);
    tab.running = true;
    tab.error = null;
    try {
      const out = await call<RunOutcome>("query_run", {
        connId: tab.connId,
        database: tab.database,
        sessionId: tab.id,
        sql,
        maxRows: MAX_ROWS,
      });
      for (const r of out.results) log(r.sql, describe(r), true);
      const withRows = out.results.filter((r) => r.columns.length > 0);
      if (out.error) {
        log("", out.error.message, false);
        tab.error = out.error.kind === "cancelled" ? "Query cancelled" : out.error.message;
      }
      if (withRows.length > 0) {
        tab.results = withRows;
        tab.edits = withRows.map(() => emptyEdits());
        tab.activeResult = withRows.length - 1;
        tab.showLog = false;
        maxRows = {};
      } else {
        tab.showLog = !out.error;
      }
      if (pending > 0 && withRows.length > 0) app.flash(`Discarded ${pending} unsubmitted change${pending === 1 ? "" : "s"}`);
      else if (!out.error && out.results.length > 0) app.flash(describe(out.results[out.results.length - 1]));
      if (out.results.some((r) => r.columns.length === 0 && /^\s*(create|drop|alter)/i.test(r.sql))) {
        // DDL changed the schema: refresh completions.
        void app.catalog(tab.connId, tab.database, true).then((c) => (catalog = c));
      }
    } catch (e) {
      tab.error = errorMessage(e);
      log(sql, tab.error, false);
    } finally {
      tab.running = false;
    }
  }

  async function run(doc: string, from: number, to: number, hasSelection: boolean) {
    if (hasSelection) {
      editor?.flash(from, to);
      return execute(doc.slice(from, to));
    }
    const span = await call<{ from: number; to: number } | null>("statement_at", { sql: doc, cursor: from, dialect });
    if (!span) {
      app.flash("Nothing to run", true);
      return;
    }
    editor?.flash(span.from, span.to);
    return execute(doc.slice(span.from, span.to));
  }

  function runAll() {
    if (!tab.sql.trim()) return;
    editor?.flash(0, tab.sql.length);
    return execute(tab.sql);
  }

  async function cancel() {
    if (!tab.running) return;
    try {
      await call("query_cancel", { sessionId: tab.id });
      app.flash("Cancelling…");
    } catch (e) {
      app.flash(errorMessage(e), true);
    }
  }

  async function fetchMore(i: number) {
    const r = tab.results[i];
    if (!r?.rerunnable || tab.running) return;
    const limit = (maxRows[i] ?? MAX_ROWS) * 4;
    tab.running = true;
    try {
      const out = await call<RunOutcome>("query_run", {
        connId: tab.connId,
        database: tab.database,
        sessionId: tab.id,
        sql: r.sql,
        maxRows: limit,
      });
      if (out.error) tab.error = out.error.message;
      else if (out.results[0]) {
        tab.results[i] = out.results[0];
        tab.edits[i] = emptyEdits();
        maxRows[i] = limit;
        app.flash(describe(out.results[0]));
      }
    } catch (e) {
      tab.error = errorMessage(e);
    } finally {
      tab.running = false;
    }
  }

  async function afterSubmit(i: number, affected: number) {
    submitting = null;
    const r = tab.results[i];
    app.flash(`Submitted: ${affected} row${affected === 1 ? "" : "s"} changed`);
    log("", `Submitted changes to ${r.editTarget?.table.table}: ${affected} rows`, true);
    if (r.rerunnable) {
      const out = await call<RunOutcome>("query_run", {
        connId: tab.connId,
        database: tab.database,
        sessionId: tab.id,
        sql: r.sql,
        maxRows: maxRows[i] ?? MAX_ROWS,
      });
      if (out.results[0]) tab.results[i] = out.results[0];
    } else {
      tab.results[i] = { ...r, rows: applyLocally(r, tab.edits[i]) };
    }
    tab.edits[i] = emptyEdits();
    pane?.focusGrid();
  }

  function startSubmit() {
    const r = result;
    if (!r) return;
    if (!r.editTarget) {
      app.flash(`Read-only: ${r.notEditableReason ?? "result cannot be edited"}`, true);
      return;
    }
    if (editCount(tab.edits[tab.activeResult]) === 0) {
      app.flash("No changes to submit");
      return;
    }
    submitting = tab.activeResult;
  }

  function exportResult() {
    if (!result) return;
    app.modal = { kind: "export", connId: tab.connId, database: tab.database, sql: result.sql, table: null };
  }

  export function insertSql(sql: string) {
    editor?.insert(sql);
  }

  function startDrag(e: MouseEvent) {
    e.preventDefault();
    const box = (e.currentTarget as HTMLElement).parentElement!.getBoundingClientRect();
    const move = (m: MouseEvent) => {
      split = Math.min(0.85, Math.max(0.12, (m.clientY - box.top) / box.height));
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  }
</script>

<div class="console">
  <div class="toolbar">
    <button class="icon run" title="Run statement at cursor ({keyLabel('Mod+Enter')})" disabled={tab.running} onclick={() => editor?.run()}>
      <Icon name="play" /> Run
    </button>
    <button class="icon" title="Run whole script ({keyLabel('Shift+Mod+Enter')})" disabled={tab.running} onclick={runAll}>
      <Icon name="console" /> Run all
    </button>
    <button class="icon stop" title="Cancel ({keyLabel('Mod+.')})" disabled={!tab.running} onclick={cancel}><Icon name="stop" /></button>
    <span class="sep"></span>
    <label class="db" title={conn?.engine === "mysql" ? "Default schema" : "Database"}>
      <Icon name={conn?.engine === "mysql" ? "schema" : "database"} size={13} />
      <select value={tab.database} onchange={(e) => changeDatabase((e.target as HTMLSelectElement).value)} onfocus={loadDatabases}>
        {#if !databases.includes(tab.database)}<option value={tab.database}>{tab.database || "(default)"}</option>{/if}
        {#each databases as d}<option value={d}>{d}</option>{/each}
      </select>
    </label>
    <span class="spacer"></span>
    {#if tab.running}<span class="muted running"><span class="spinner"></span> Running…</span>{/if}
    <button class="icon" title="Query history ({keyLabel('Mod+Y')})" onclick={() => (app.modal = { kind: "history" })}><Icon name="history" /></button>
  </div>

  <div class="split" style="grid-template-rows: {split}fr 5px {1 - split}fr">
    <div class="editor-wrap">
      <SqlEditor
        bind:this={editor}
        bind:value={tab.sql}
        {dialect}
        {catalog}
        defaultSchema={conn?.engine === "mysql" ? tab.database : ""}
        onRun={run}
        onRunAll={runAll}
        onCancel={cancel}
      />
    </div>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="divider" onmousedown={startDrag}></div>
    <div class="results">
      <div class="rtabs">
        {#each tab.results as r, i}
          <button class="rtab" class:on={!tab.showLog && i === tab.activeResult} onclick={() => { tab.activeResult = i; tab.showLog = false; }} title={r.sql}>
            Result {i + 1}
            {#if editCount(tab.edits[i] ?? emptyEdits()) > 0}<span class="dot"></span>{/if}
          </button>
        {/each}
        <button class="rtab" class:on={tab.showLog || tab.results.length === 0} onclick={() => (tab.showLog = true)}>Output</button>
      </div>
      <div class="rbody">
        {#if tab.error}
          <div class="errbar">
            <span class="error-text">{tab.error}</span>
            <button class="icon" title="Dismiss" onclick={() => (tab.error = null)}><Icon name="x" size={12} /></button>
          </div>
        {/if}
        {#if !tab.showLog && result}
          <div class="rpane">
            <ResultPane bind:this={pane} {result} edits={tab.edits[tab.activeResult]} connId={tab.connId} onSubmit={startSubmit} onExport={exportResult}>
              {#snippet status()}
                <span>{result.rows.length.toLocaleString()} row{result.rows.length === 1 ? "" : "s"}</span>
                {#if result.truncated}
                  <span class="warn">more available</span>
                  {#if result.rerunnable}
                    <button class="link" onclick={() => fetchMore(tab.activeResult)}>Fetch more</button>
                  {/if}
                {/if}
                <span>{result.elapsedMs} ms</span>
                <span class="faint mono sqlpreview" title={result.sql}>{result.sql.replace(/\s+/g, " ").slice(0, 140)}</span>
              {/snippet}
            </ResultPane>
          </div>
        {:else}
          <div class="log">
            {#if tab.log.length === 0}
              <div class="faint hint">
                Run a statement with <kbd>{keyLabel("Mod+Enter")}</kbd>, the whole script with <kbd>{keyLabel("Shift+Mod+Enter")}</kbd>.
              </div>
            {/if}
            {#each tab.log.slice().reverse() as entry}
              <div class="logline" class:bad={!entry.ok}>
                <span class="faint time">{new Date(entry.at).toLocaleTimeString()}</span>
                <span class="msg">{entry.message}</span>
                {#if entry.sql}<span class="faint mono lsql">{entry.sql.replace(/\s+/g, " ").slice(0, 200)}</span>{/if}
              </div>
            {/each}
          </div>
        {/if}
      </div>
    </div>
  </div>
</div>

{#if submitting !== null && tab.results[submitting]?.editTarget}
  {@const i = submitting}
  <SubmitDialog
    connId={tab.connId}
    database={tab.database}
    target={tab.results[i].editTarget!}
    edits={toRowEdits(tab.results[i], tab.edits[i])}
    onDone={(n) => afterSubmit(i, n)}
    onClose={() => { submitting = null; pane?.focusGrid(); }}
  />
{/if}

<style>
  .console {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .toolbar {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
    min-height: 34px;
  }
  .run {
    color: var(--ok) !important;
    font-weight: 500;
  }
  .stop:not(:disabled) {
    color: var(--danger) !important;
  }
  .sep {
    width: 1px;
    height: 16px;
    background: var(--border);
    margin: 0 4px;
  }
  .db {
    display: flex;
    align-items: center;
    gap: 5px;
    color: var(--text-muted);
  }
  .db select {
    padding: 1px 6px;
    font-size: 12px;
    max-width: 220px;
  }
  .spacer {
    flex: 1;
  }
  .running {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    margin-right: 6px;
  }
  .split {
    flex: 1;
    min-height: 0;
    display: grid;
    /* An implicit auto column grows to the result grid's full width, which
       leaves the grid nothing to scroll horizontally. */
    grid-template-columns: minmax(0, 1fr);
  }
  .editor-wrap {
    min-height: 0;
    overflow: hidden;
  }
  .divider {
    background: var(--border);
    cursor: row-resize;
    height: 5px;
    border-top: 2px solid var(--bg);
    border-bottom: 2px solid var(--bg);
  }
  .results {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .rtabs {
    display: flex;
    gap: 2px;
    padding: 3px 6px 0;
    border-bottom: 1px solid var(--border);
    background: var(--bg-side);
    overflow-x: auto;
    flex: none;
  }
  .rtab {
    border: none;
    background: transparent;
    padding: 4px 10px 5px;
    border-radius: 5px 5px 0 0;
    color: var(--text-muted);
    font-size: 12px;
    display: inline-flex;
    align-items: center;
    gap: 5px;
    border-bottom: 2px solid transparent;
  }
  .rtab.on {
    color: var(--text);
    border-bottom-color: var(--accent);
  }
  .dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--warn);
  }
  .rbody {
    flex: 1;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .rpane {
    flex: 1;
    min-height: 0;
  }
  .errbar {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    padding: 8px 10px;
    background: var(--danger-soft);
    border-bottom: 1px solid var(--border);
    max-height: 30%;
    overflow: auto;
    flex: none;
  }
  .errbar .error-text {
    flex: 1;
    font-family: var(--font-mono);
    font-size: 12px;
  }
  .log {
    flex: 1;
    overflow: auto;
    padding: 6px 0;
    user-select: text;
    -webkit-user-select: text;
  }
  .hint {
    padding: 14px;
  }
  .logline {
    display: flex;
    gap: 10px;
    padding: 2px 12px;
    font-size: 12px;
    align-items: baseline;
  }
  .logline.bad .msg {
    color: var(--danger);
  }
  .time {
    flex: none;
    font-variant-numeric: tabular-nums;
  }
  .msg {
    flex: none;
    white-space: pre-wrap;
    max-width: 60%;
  }
  .lsql,
  .sqlpreview {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  .warn {
    color: var(--warn);
  }
  button.link {
    border: none;
    background: none;
    color: var(--accent);
    padding: 0;
    font-size: 12px;
  }
  button.link:hover {
    text-decoration: underline;
    background: none;
  }
</style>
