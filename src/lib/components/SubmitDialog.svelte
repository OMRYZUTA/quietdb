<script lang="ts">
  import { modalFocus } from "../modal";
  import { onMount, tick } from "svelte";
  import { call, errorMessage } from "../ipc";
  import { keyLabel } from "../sql";
  import { app } from "../state.svelte";
  import type { EditTarget, GeneratedStatement, RowEdit } from "../types";

  let {
    connId,
    database,
    target,
    edits,
    onDone,
    onClose,
  }: {
    connId: string;
    database: string;
    target: EditTarget;
    edits: RowEdit[];
    onDone: (affected: number) => void;
    onClose: () => void;
  } = $props();

  let statements = $state<GeneratedStatement[] | null>(null);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let submitBtn = $state<HTMLButtonElement | null>(null);
  const conn = $derived(app.connection(connId));

  onMount(async () => {
    try {
      statements = await call<GeneratedStatement[]>("edits_preview", { connId, database, target, edits });
      await tick();
      submitBtn?.focus();
    } catch (e) {
      error = errorMessage(e);
    }
  });

  async function submit() {
    if (!statements || busy) return;
    busy = true;
    error = null;
    try {
      const counts = await call<number[]>("edits_apply", { connId, database, target, edits });
      onDone(counts.reduce((a, b) => a + b, 0));
    } catch (e) {
      error = errorMessage(e);
      submitBtn?.focus();
    } finally {
      busy = false;
    }
  }

  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void submit();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="scrim" {@attach modalFocus} onmousedown={(e) => e.target === e.currentTarget && onClose()} onkeydown={onKey}>
  <div class="sheet" style="width: min(860px, 92vw)">
    <div class="sheet-head">
      {#if conn?.color}<span class="tag-dot tag-{conn.color}" style="background: var(--tag)"></span>{/if}
      Submit changes to {target.table.schema}.{target.table.table}
      <span class="muted" style="font-weight: 400; margin-left: auto">{conn?.name}</span>
    </div>
    <div class="sheet-body">
      {#if statements === null && !error}
        <div class="muted"><span class="spinner"></span> Generating SQL…</div>
      {:else if statements}
        <p class="muted" style="margin: 0 0 8px">
          {statements.length} statement{statements.length === 1 ? "" : "s"} will run in one transaction. Each must affect exactly one row,
          or everything is rolled back.
        </p>
        <pre class="sql mono">{statements.map((s) => s.sql + ";").join("\n")}</pre>
      {/if}
      {#if error}
        <div class="error-text" style="margin-top: 10px">{error}</div>
        {#if statements}<div class="muted" style="margin-top: 6px">Nothing was changed: the transaction was rolled back.</div>{/if}
      {/if}
    </div>
    <div class="sheet-foot">
      <button onclick={onClose}>Cancel</button>
      <button class="primary" bind:this={submitBtn} disabled={!statements} aria-busy={busy} onclick={submit}>
        {busy ? "Submitting…" : "Submit"} <span style="opacity: 0.75; margin-left: 4px">{keyLabel("Mod+Enter")}</span>
      </button>
    </div>
  </div>
</div>

<style>
  .sql {
    margin: 0;
    padding: 10px 12px;
    background: var(--bg-side);
    border: 1px solid var(--border);
    border-radius: 6px;
    white-space: pre-wrap;
    word-break: break-word;
    max-height: 50vh;
    overflow: auto;
    user-select: text;
    -webkit-user-select: text;
    line-height: 1.55;
  }
</style>
