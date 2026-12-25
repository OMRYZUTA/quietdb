<script lang="ts">
  import { onMount, tick } from "svelte";
  import { toRowEdits, type SortDir } from "../grid";
  import { keyLabel, quoteIdent, friendlyIdent } from "../sql";
  import { app, editCount, type TableTab } from "../state.svelte";
  import Icon from "./Icon.svelte";
  import ResultPane from "./ResultPane.svelte";
  import SubmitDialog from "./SubmitDialog.svelte";

  let { tab }: { tab: TableTab } = $props();

  let whereEl = $state<HTMLInputElement | null>(null);
  let pane = $state<ResultPane | null>(null);
  let submitting = $state(false);
  const conn = $derived(app.connection(tab.connId));
  const dialect = $derived(app.dialect(tab.connId));
  const result = $derived(tab.result);
  const pending = $derived(editCount(tab.edits));

  onMount(() => {
    if (!tab.result && !tab.running) void reload();
    else tick().then(() => pane?.focusGrid());
  });

  async function reload() {
    await app.loadTable(tab);
    await tick();
    if (document.activeElement === document.body || !document.activeElement) pane?.focusGrid();
  }

  function applyFilter() {
    tab.page = 0;
    app.persist();
    void reload().then(() => pane?.focusGrid());
  }

  /** Grid header sort maps to ORDER BY so the database sorts the whole table. */
  const sort = $derived.by((): { col: number; dir: SortDir } | null => {
    if (!result) return null;
    const m = tab.orderBy.trim().match(/^(.+?)\s+(asc|desc)$/i);
    if (!m) return null;
    const col = result.columns.findIndex((c) => m[1] === quoteIdent(dialect, c.name) || m[1] === c.name);
    return col >= 0 ? { col, dir: m[2].toLowerCase() as SortDir } : null;
  });

  function onSort(s: { col: number; dir: SortDir } | null) {
    if (!result) return;
    tab.orderBy = s ? `${quoteIdent(dialect, result.columns[s.col].name)} ${s.dir.toUpperCase()}` : "";
    applyFilter();
  }

  function page(delta: number) {
    if (pending > 0) {
      app.flash("Submit or revert pending changes before paging", true);
      return;
    }
    tab.page = Math.max(0, tab.page + delta);
    void reload();
  }

  function startSubmit() {
    if (!result?.editTarget) {
      app.flash(`Read-only: ${result?.notEditableReason ?? "table cannot be edited"}`, true);
      return;
    }
    if (pending === 0) {
      app.flash("No changes to submit");
      return;
    }
    submitting = true;
  }

  async function afterSubmit(n: number) {
    submitting = false;
    app.flash(`Submitted: ${n} row${n === 1 ? "" : "s"} changed`);
    await reload();
    pane?.focusGrid();
  }

  function filterKey(e: KeyboardEvent) {
    if (e.key === "Enter") {
      e.preventDefault();
      applyFilter();
    } else if (e.key === "Escape") {
      e.preventDefault();
      pane?.focusGrid();
    }
  }

  const first = $derived(tab.page * tab.pageSize + 1);
  const last = $derived(tab.page * tab.pageSize + (result?.rows.length ?? 0));
</script>

<div class="tableview">
  <div class="toolbar">
    <span class="title" title="{tab.table.schema}.{tab.table.table}">
      <Icon name="table" />
      <span class="faint">{tab.table.schema}.</span>{tab.table.table}
    </span>
    <div class="clause">
      <span class="kw">WHERE</span>
      <input bind:this={whereEl} bind:value={tab.where} placeholder="e.g. id > 100" onkeydown={filterKey} spellcheck="false" class="mono" />
    </div>
    <div class="clause">
      <span class="kw">ORDER BY</span>
      <input bind:value={tab.orderBy} placeholder={tab.pk?.length ? tab.pk.map((c) => friendlyIdent(dialect, c)).join(", ") : ""} onkeydown={filterKey} spellcheck="false" class="mono" />
    </div>
    <button class="icon" title="Reload ({keyLabel('Mod+R')})" onclick={reload} disabled={tab.running}><Icon name="refresh" /></button>
    <span class="sep"></span>
    <button class="icon" title="Import CSV…" disabled={conn?.readOnly} onclick={() => (app.modal = { kind: "import", connId: tab.connId, database: tab.database, table: tab.table })}>
      <Icon name="download" />
    </button>
    <button class="icon" title="Export table…" onclick={() => (app.modal = { kind: "export", connId: tab.connId, database: tab.database, sql: null, table: tab.table })}>
      <Icon name="upload" />
    </button>
  </div>

  {#if tab.error}
    <div class="errbar"><span class="error-text">{tab.error}</span></div>
  {/if}

  <div class="body">
    {#if result}
      <ResultPane
        bind:this={pane}
        {result}
        edits={tab.edits}
        connId={tab.connId}
        showFilter={false}
        {sort}
        {onSort}
        focusColumn={tab.focusColumn}
        onFocusDone={() => (tab.focusColumn = null)}
        onSubmit={startSubmit}
        onReload={reload}
        onFind={() => whereEl?.focus()}
      >
        {#snippet status()}
          {#if result.rows.length > 0}
            <span>Rows {first.toLocaleString()}–{last.toLocaleString()}</span>
          {:else}
            <span>No rows</span>
          {/if}
          <button class="icon" title="Previous page" disabled={tab.page === 0 || tab.running} onclick={() => page(-1)}><Icon name="prev" size={12} /></button>
          <button class="icon" title="Next page" disabled={!result.truncated || tab.running} onclick={() => page(1)}><Icon name="next" size={12} /></button>
          <span>{result.elapsedMs} ms</span>
          {#if tab.running}<span class="spinner"></span>{/if}
          <span class="spacer"></span>
          {#if !result.editTarget && result.notEditableReason}<span class="faint">{result.notEditableReason}</span>{/if}
        {/snippet}
      </ResultPane>
    {:else if tab.running}
      <div class="loading muted"><span class="spinner"></span> Loading {tab.table.table}…</div>
    {/if}
  </div>
</div>

{#if submitting && result?.editTarget}
  <SubmitDialog
    connId={tab.connId}
    database={tab.database}
    target={result.editTarget}
    edits={toRowEdits(result, tab.edits)}
    onDone={afterSubmit}
    onClose={() => { submitting = false; pane?.focusGrid(); }}
  />
{/if}

<style>
  .tableview {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .toolbar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
    min-height: 36px;
  }
  .title {
    display: flex;
    align-items: center;
    gap: 6px;
    font-weight: 600;
    white-space: nowrap;
    max-width: 260px;
    overflow: hidden;
    text-overflow: ellipsis;
    color: var(--text);
  }
  .title .faint {
    font-weight: 400;
  }
  .clause {
    display: flex;
    align-items: center;
    gap: 6px;
    flex: 1;
    min-width: 120px;
  }
  .clause:nth-of-type(2) {
    flex: 0.6;
  }
  .kw {
    font-size: 11px;
    font-weight: 600;
    color: var(--text-faint);
    letter-spacing: 0.02em;
    white-space: nowrap;
  }
  .clause input {
    flex: 1;
    padding: 2px 7px;
    font-size: 12px;
  }
  .sep {
    width: 1px;
    height: 16px;
    background: var(--border);
  }
  .errbar {
    padding: 8px 12px;
    background: var(--danger-soft);
    border-bottom: 1px solid var(--border);
    font-family: var(--font-mono);
    font-size: 12px;
  }
  .body {
    flex: 1;
    min-height: 0;
  }
  .loading {
    padding: 20px;
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .spacer {
    flex: 1;
  }
</style>
