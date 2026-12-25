<script lang="ts">
  // One result set with its toolbar: quick filter, row count, pending edit
  // actions and export. Shared by console results and table tabs.
  import type { Snippet } from "svelte";
  import { clearEdits, editCount, type GridEdits } from "../state.svelte";
  import { keyLabel } from "../sql";
  import type { StatementResult } from "../types";
  import Icon from "./Icon.svelte";
  import ResultGrid from "./ResultGrid.svelte";
  import type { SortDir } from "../grid";

  let {
    result,
    edits,
    connId,
    showFilter = true,
    sort = null,
    onSort,
    focusColumn = null,
    onFocusDone,
    onSubmit,
    onReload,
    onExport,
    onFind,
    extra,
    status,
  }: {
    result: StatementResult;
    edits: GridEdits;
    connId: string;
    showFilter?: boolean;
    sort?: { col: number; dir: SortDir } | null;
    onSort?: (s: { col: number; dir: SortDir } | null) => void;
    focusColumn?: string | null;
    onFocusDone?: () => void;
    onSubmit: () => void;
    onReload?: () => void;
    onExport?: () => void;
    onFind?: () => void;
    extra?: Snippet;
    status?: Snippet;
  } = $props();

  let filter = $state("");
  let filterEl = $state<HTMLInputElement | null>(null);
  let grid = $state<ResultGrid | null>(null);
  const pending = $derived(editCount(edits));

  function find() {
    if (onFind) onFind();
    else filterEl?.focus();
  }

  function filterKey(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      filter = "";
      grid?.focus();
    } else if (e.key === "Enter" || e.key === "ArrowDown") {
      e.preventDefault();
      grid?.focus();
    }
  }

  export function focusGrid() {
    grid?.focus();
  }
</script>

<div class="pane">
  <div class="bar">
    {#if extra}{@render extra()}{/if}
    {#if result.editTarget}
      <button class="icon" title="Add row ({keyLabel('Mod+N')})" onclick={() => grid?.addRow()}><Icon name="plus" /></button>
      <button class="icon" title="Delete selected rows ({keyLabel('Mod+Backspace')})" onclick={() => { grid?.deleteRows(); grid?.focus(); }}><Icon name="minus" /></button>
    {/if}
    {#if showFilter}
      <div class="filter">
        <Icon name="filter" size={12} />
        <input bind:this={filterEl} bind:value={filter} placeholder="Filter rows  {keyLabel('Mod+F')}" onkeydown={filterKey} spellcheck="false" />
      </div>
    {/if}
    <span class="spacer"></span>
    {#if pending > 0}
      <span class="pending">{pending} pending change{pending === 1 ? "" : "s"}</span>
      <button class="icon" title="Revert all changes" onclick={() => clearEdits(edits)}><Icon name="undo" /> Revert</button>
      <button class="primary small" title="Preview and submit ({keyLabel('Mod+Enter')} in grid)" onclick={onSubmit}>
        <Icon name="check" size={12} /> Submit…
      </button>
    {/if}
    {#if result.editTarget}
      <span class="badge ok" title="Edits write to {result.editTarget.table.schema}.{result.editTarget.table.table}">editable</span>
    {:else if result.notEditableReason}
      <span class="badge" title={result.notEditableReason}>read-only</span>
    {/if}
    {#if onExport}
      <button class="icon" title="Export…" onclick={onExport}><Icon name="upload" /></button>
    {/if}
  </div>
  <div class="gridwrap">
    <ResultGrid
      bind:this={grid}
      {result}
      {edits}
      {connId}
      {filter}
      {sort}
      {onSort}
      {focusColumn}
      {onFocusDone}
      {onSubmit}
      {onReload}
      onFind={find}
    />
  </div>
  {#if status}
    <div class="foot">{@render status()}</div>
  {/if}
</div>

<style>
  .pane {
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4px 8px;
    border-bottom: 1px solid var(--border);
    min-height: 34px;
    flex-wrap: nowrap;
    overflow: hidden;
  }
  .filter {
    display: flex;
    align-items: center;
    gap: 5px;
    color: var(--text-faint);
    flex: 0 1 220px;
    min-width: 120px;
  }
  .filter input {
    width: 100%;
    padding: 2px 7px;
    font-size: 12px;
  }
  .spacer {
    flex: 1;
  }
  .pending {
    color: var(--warn);
    font-size: 12px;
    white-space: nowrap;
  }
  button.small {
    padding: 1px 9px;
    font-size: 12px;
    display: inline-flex;
    align-items: center;
    gap: 4px;
  }
  .badge {
    font-size: 11px;
    padding: 1px 7px;
    border-radius: 10px;
    background: var(--bg-hover);
    color: var(--text-muted);
    white-space: nowrap;
  }
  .badge.ok {
    background: var(--new-bg);
    color: var(--ok);
  }
  .gridwrap {
    flex: 1;
    min-height: 0;
  }
  .foot :global(> *) {
    white-space: nowrap;
    flex: none;
  }
  .foot :global(> .sqlpreview) {
    flex: 1;
    min-width: 0;
    text-align: right;
  }
  .foot {
    border-top: 1px solid var(--border);
    padding: 3px 10px;
    font-size: 12px;
    color: var(--text-muted);
    display: flex;
    gap: 12px;
    align-items: center;
    min-height: 26px;
  }
</style>
