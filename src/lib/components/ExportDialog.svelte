<script lang="ts">
  import { modalFocus } from "../modal";
  import { onMount } from "svelte";
  import { call, errorMessage, pickSavePath, waitJob } from "../ipc";
  import { qualify } from "../sql";
  import { app } from "../state.svelte";
  import type { TableRef } from "../types";

  let { connId, database, sql, table }: { connId: string; database: string; sql: string | null; table: TableRef | null } = $props();

  type Fmt = "csv" | "json" | "sql";
  const dialect = $derived(app.dialect(connId));
  let format = $state<Fmt>("csv");
  let header = $state(true);
  let tableName = $state("");
  let jobId = $state<string | null>(null);
  let rows = $state(0);
  let done = $state<{ rows: number; path: string } | null>(null);
  let error = $state<string | null>(null);
  let startBtn = $state<HTMLButtonElement | null>(null);

  onMount(() => {
    tableName = table ? qualify(dialect, table.schema, table.table) : "";
    startBtn?.focus();
  });

  const what = $derived(table ? `${table.schema}.${table.table}` : "query result");

  async function start() {
    error = null;
    done = null;
    const base = (table?.table ?? "export").replace(/[^\w.-]+/g, "_");
    const path = await pickSavePath(`${base}.${format}`, [format]);
    if (!path) return;
    rows = 0;
    try {
      const r = await call<{ jobId: string }>("export_start", {
        connId,
        database,
        sql: table ? null : sql,
        table,
        path,
        options: { format, header, table: format === "sql" && tableName.trim() ? tableName.trim() : null },
      });
      jobId = r.jobId;
      const st = await waitJob<{ rows: number; path: string }>(r.jobId, (n) => (rows = n));
      jobId = null;
      if (st.state === "done" && st.result) {
        done = st.result;
        app.flash(`Exported ${st.result.rows.toLocaleString()} rows to ${st.result.path}`);
      } else if (st.state === "cancelled") {
        error = "Export cancelled; no file was written.";
      } else {
        error = st.error?.message ?? "Export failed";
      }
    } catch (e) {
      jobId = null;
      error = errorMessage(e);
    }
  }

  async function cancel() {
    if (jobId) await call("job_cancel", { id: jobId });
  }

  function close() {
    if (jobId) return;
    app.modal = null;
  }

  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      if (jobId) void cancel();
      else close();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="scrim" {@attach modalFocus} onmousedown={(e) => e.target === e.currentTarget && close()} onkeydown={onKey}>
  <div class="sheet" style="width: 500px">
    <div class="sheet-head">Export {what}</div>
    <div class="sheet-body">
      {#if !table && sql}
        <p class="muted note">Runs the statement again and streams every row to the file, not only the rows shown in the grid.</p>
        <pre class="mono stmt">{sql.length > 400 ? sql.slice(0, 400) + "…" : sql}</pre>
      {/if}
      <div class="form-grid">
        <span class="lbl">Format</span>
        <div class="fmts">
          {#each [["csv", "CSV"], ["json", "JSON"], ["sql", "SQL INSERT"]] as [f, label]}
            <label class="radio"><input type="radio" name="fmt" value={f} bind:group={format} /> {label}</label>
          {/each}
        </div>
        {#if format === "csv"}
          <span></span>
          <label class="radio"><input type="checkbox" bind:checked={header} /> Header row</label>
        {/if}
        {#if format === "sql"}
          <label for="x-table">Table name</label>
          <input id="x-table" class="mono" bind:value={tableName} placeholder={'"my_table"'} spellcheck="false" />
        {/if}
      </div>
      {#if jobId}
        <div class="progress"><span class="spinner"></span> Exporting… {rows.toLocaleString()} rows</div>
      {/if}
      {#if done}
        <div class="ok">Exported {done.rows.toLocaleString()} rows to <span class="mono path">{done.path}</span></div>
      {/if}
      {#if error}
        <div class="error-text" style="margin-top: 12px">{error}</div>
      {/if}
    </div>
    <div class="sheet-foot">
      {#if jobId}
        <button onclick={cancel}>Cancel export</button>
      {:else}
        <button onclick={close}>{done ? "Close" : "Cancel"}</button>
        <button class="primary" bind:this={startBtn} onclick={start}>Export…</button>
      {/if}
    </div>
  </div>
</div>

<style>
  .note {
    margin: 0 0 6px;
  }
  .stmt {
    margin: 0 0 14px;
    padding: 6px 10px;
    background: var(--bg-side);
    border: 1px solid var(--border);
    border-radius: 6px;
    white-space: pre-wrap;
    max-height: 90px;
    overflow: auto;
  }
  .lbl {
    color: var(--text-muted);
    text-align: right;
  }
  .fmts {
    display: flex;
    gap: 14px;
  }
  .radio {
    display: flex;
    align-items: center;
    gap: 5px;
    text-align: left !important;
    color: var(--text) !important;
  }
  .progress {
    margin-top: 14px;
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .ok {
    margin-top: 14px;
    padding: 8px 10px;
    background: var(--new-bg);
    color: var(--ok);
    border-radius: 6px;
    word-break: break-all;
  }
  .path {
    user-select: text;
    -webkit-user-select: text;
  }
</style>
