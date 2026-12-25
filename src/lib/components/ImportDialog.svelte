<script lang="ts">
  import { modalFocus } from "../modal";
  import { onMount } from "svelte";
  import { call, errorMessage, pickOpenPath, waitJob } from "../ipc";
  import { app } from "../state.svelte";
  import type { ColumnInfo, CsvPreview, ImportReport, TableRef } from "../types";

  let { connId, database, table }: { connId: string; database: string; table: TableRef } = $props();

  let path = $state<string | null>(null);
  let delimiter = $state(",");
  let hasHeader = $state(true);
  let emptyAsNull = $state(true);
  let onError = $state<"abort" | "skip">("abort");
  let preview = $state<CsvPreview | null>(null);
  let columns = $state<ColumnInfo[]>([]);
  let mapping = $state<string[]>([]);
  let error = $state<string | null>(null);
  let jobId = $state<string | null>(null);
  let rows = $state(0);
  let report = $state<ImportReport | null>(null);

  onMount(async () => {
    try {
      columns = await call<ColumnInfo[]>("columns", { connId, database, schema: table.schema, table: table.table });
    } catch (e) {
      error = errorMessage(e);
    }
    await choose();
  });

  async function choose() {
    const p = await pickOpenPath(["csv", "tsv", "txt"]);
    if (!p) {
      if (!path) app.modal = null;
      return;
    }
    path = p;
    if (/\.tsv$/i.test(p)) delimiter = "\t";
    await loadPreview();
  }

  async function loadPreview() {
    if (!path) return;
    error = null;
    report = null;
    try {
      preview = await call<CsvPreview>("import_preview", { path, options: { delimiter, hasHeader } });
      // Auto-map by name, ignoring case and punctuation.
      const norm = (s: string) => s.toLowerCase().replace(/[^a-z0-9]/g, "");
      mapping = preview.headers.map((h, i) => {
        const byName = columns.find((c) => norm(c.name) === norm(h));
        if (byName && hasHeader) return byName.name;
        if (!hasHeader && columns[i]) return columns[i].name;
        return "";
      });
    } catch (e) {
      error = errorMessage(e);
      preview = null;
    }
  }

  const mappedCount = $derived(mapping.filter(Boolean).length);
  const duplicate = $derived(mapping.filter(Boolean).find((m, i, a) => a.indexOf(m) !== i));
  const missingRequired = $derived(columns.filter((c) => !c.nullable && c.default === null && !mapping.includes(c.name)).map((c) => c.name));

  async function start() {
    if (!path || mappedCount === 0 || duplicate) return;
    error = null;
    report = null;
    rows = 0;
    try {
      const r = await call<{ jobId: string }>("import_start", {
        connId,
        database,
        table,
        path,
        options: { delimiter, hasHeader, mapping: mapping.map((m) => m || null), emptyAsNull, onError, batchSize: 500 },
      });
      jobId = r.jobId;
      const st = await waitJob<ImportReport>(r.jobId, (n) => (rows = n));
      jobId = null;
      if (st.state === "done" && st.result) {
        report = st.result;
        if (report.committed) app.flash(`Imported ${report.rowsLoaded.toLocaleString()} rows into ${table.table}`);
        const tab = app.tabs.find((t) => t.kind === "table" && t.table.schema === table.schema && t.table.table === table.table && t.connId === connId);
        if (tab && tab.kind === "table" && report.committed) void app.loadTable(tab);
      } else if (st.state === "cancelled") {
        error = "Import cancelled; the transaction was rolled back.";
      } else {
        error = st.error?.message ?? "Import failed";
      }
    } catch (e) {
      jobId = null;
      error = errorMessage(e);
    }
  }

  function close() {
    if (jobId) return;
    app.modal = null;
  }

  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      if (jobId) void call("job_cancel", { id: jobId });
      else close();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="scrim" {@attach modalFocus} onmousedown={(e) => e.target === e.currentTarget && close()} onkeydown={onKey}>
  <div class="sheet" style="width: min(900px, 94vw)">
    <div class="sheet-head">Import CSV into {table.schema}.{table.table}</div>
    <div class="sheet-body">
      <div class="opts">
        <button onclick={choose} disabled={!!jobId}>Choose file…</button>
        <span class="mono path" title={path}>{path ?? "No file"}</span>
      </div>
      <div class="opts">
        <label>Delimiter
          <select bind:value={delimiter} onchange={loadPreview}>
            <option value=",">Comma</option>
            <option value={"\t"}>Tab</option>
            <option value=";">Semicolon</option>
            <option value="|">Pipe</option>
          </select>
        </label>
        <label><input type="checkbox" bind:checked={hasHeader} onchange={loadPreview} /> First row is a header</label>
        <label><input type="checkbox" bind:checked={emptyAsNull} /> Empty values are NULL</label>
        <label>On bad rows
          <select bind:value={onError}>
            <option value="abort">Roll back everything</option>
            <option value="skip">Skip them, load the rest</option>
          </select>
        </label>
      </div>

      {#if preview}
        <div class="mapwrap">
          <table class="map">
            <thead>
              <tr>
                <th class="rowhead">CSV column</th>
                {#each preview.headers as h}<th class="mono">{h}</th>{/each}
              </tr>
              <tr>
                <th class="rowhead">Loads into</th>
                {#each preview.headers as _, i}
                  <th>
                    <select bind:value={mapping[i]} class:skip={!mapping[i]}>
                      <option value="">— skip —</option>
                      {#each columns as c}<option value={c.name}>{c.name}</option>{/each}
                    </select>
                  </th>
                {/each}
              </tr>
            </thead>
            <tbody>
              {#each preview.rows as r, ri}
                <tr>
                  <td class="rowhead lineno">{ri + (hasHeader ? 2 : 1)}</td>
                  {#each preview.headers as _, i}
                    <td class="mono" class:skip={!mapping[i]} class:null={emptyAsNull && (r[i] ?? "") === ""}>{(r[i] ?? "") === "" && emptyAsNull ? "NULL" : r[i]}</td>
                  {/each}
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
        <div class="summary muted">
          {mappedCount} of {preview.headers.length} columns mapped · showing the first {preview.rows.length} rows
          {#if duplicate}<span class="error-text"> · {duplicate} is mapped twice</span>{/if}
          {#if missingRequired.length}<span class="warn"> · required columns not mapped: {missingRequired.join(", ")}</span>{/if}
        </div>
      {/if}

      {#if jobId}
        <div class="progress"><span class="spinner"></span> Importing… {rows.toLocaleString()} rows loaded</div>
      {/if}
      {#if report}
        <div class="report" class:bad={!report.committed}>
          {#if report.committed}
            Loaded {report.rowsLoaded.toLocaleString()} of {report.rowsRead.toLocaleString()} rows.
            {#if report.errors.length}{report.errors.length + report.moreErrors} rows skipped.{/if}
          {:else}
            Nothing was imported: the transaction was rolled back ({report.rowsRead.toLocaleString()} rows read).
          {/if}
        </div>
        {#if report.errors.length}
          <div class="errors mono">
            {#each report.errors as e}<div><span class="faint">line {e.line}:</span> {e.message}</div>{/each}
            {#if report.moreErrors}<div class="faint">…and {report.moreErrors} more</div>{/if}
          </div>
        {/if}
      {/if}
      {#if error}<div class="error-text" style="margin-top: 10px">{error}</div>{/if}
    </div>
    <div class="sheet-foot">
      {#if jobId}
        <button onclick={() => call("job_cancel", { id: jobId })}>Cancel import</button>
      {:else}
        <button onclick={close}>{report?.committed ? "Close" : "Cancel"}</button>
        {#if !report?.committed}
          <button class="primary" disabled={!preview || mappedCount === 0 || !!duplicate} onclick={start}>Import</button>
        {/if}
      {/if}
    </div>
  </div>
</div>

<style>
  .opts {
    display: flex;
    gap: 16px;
    align-items: center;
    margin-bottom: 10px;
    flex-wrap: wrap;
  }
  .opts label {
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .path {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--text-muted);
    min-width: 0;
    flex: 1;
  }
  .mapwrap {
    overflow: auto;
    max-height: 320px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
  .map {
    border-collapse: collapse;
    font-size: 12px;
  }
  .map th,
  .map td {
    border-bottom: 1px solid var(--border);
    border-right: 1px solid var(--border);
    padding: 3px 8px;
    white-space: nowrap;
    text-align: left;
    max-width: 220px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .map thead th {
    background: var(--bg-header);
    position: sticky;
    top: 0;
  }
  .map thead tr:nth-child(2) th {
    top: 25px;
  }
  .map select {
    font-size: 12px;
    padding: 1px 4px;
    width: 100%;
    min-width: 110px;
  }
  .map select.skip {
    color: var(--text-faint);
  }
  .rowhead {
    color: var(--text-faint);
    font-weight: 400;
  }
  td.skip {
    color: var(--text-faint);
    text-decoration: line-through;
  }
  td.null {
    color: var(--null);
    font-style: italic;
  }
  .summary {
    margin-top: 6px;
    font-size: 12px;
  }
  .warn {
    color: var(--warn);
  }
  .progress {
    margin-top: 12px;
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .report {
    margin-top: 12px;
    padding: 8px 10px;
    border-radius: 6px;
    background: var(--new-bg);
    color: var(--ok);
  }
  .report.bad {
    background: var(--danger-soft);
    color: var(--danger);
  }
  .lineno {
    text-align: right !important;
    font-variant-numeric: tabular-nums;
    font-size: 11px;
  }
  .errors > div {
    white-space: pre-wrap;
    margin-bottom: 4px;
  }
  .errors {
    margin-top: 6px;
    max-height: 140px;
    overflow: auto;
    font-size: 12px;
    user-select: text;
    -webkit-user-select: text;
    padding: 6px 8px;
    border: 1px solid var(--border);
    border-radius: 6px;
  }
</style>
