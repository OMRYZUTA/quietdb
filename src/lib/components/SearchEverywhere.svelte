<script lang="ts">
  import { modalFocus } from "../modal";
  import { onMount, tick } from "svelte";
  import { errorMessage } from "../ipc";
  import { search, type SearchHit, type SearchItem } from "../fuzzy";
  import { keyLabel, shortType } from "../sql";
  import { app } from "../state.svelte";
  import Icon from "./Icon.svelte";

  let { connId, database }: { connId: string; database: string } = $props();

  let query = $state("");
  let items = $state<SearchItem[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let active = $state(0);
  let input: HTMLInputElement;
  let list = $state<HTMLDivElement | null>(null);
  const conn = $derived(app.connection(connId));

  onMount(async () => {
    input.focus();
    await load(false);
  });

  async function load(force: boolean) {
    loading = true;
    error = null;
    try {
      const entries = await app.catalog(connId, database, force);
      const out: SearchItem[] = [];
      for (const e of entries) {
        out.push({ kind: e.kind, schema: e.schema, table: e.table, text: `${e.schema}.${e.table}` });
        for (const c of e.columns) {
          out.push({ kind: "column", schema: e.schema, table: e.table, column: c.name, typeName: shortType(c.typeName), text: `${e.table}.${c.name}` });
        }
      }
      items = out;
    } catch (e) {
      error = errorMessage(e);
    } finally {
      loading = false;
    }
  }

  const hits = $derived(search(items, query, 200));
  const tableCount = $derived(items.filter((i) => i.kind !== "column").length);

  $effect(() => {
    void query;
    active = 0;
  });

  /** Table tabs and tree nodes key MySQL objects by schema only. */
  function tabDatabase(): string {
    return conn?.engine === "mysql" ? "" : database;
  }

  function choose(hit: SearchHit | undefined, reveal: boolean) {
    if (!hit) return;
    // Props read through app.modal, so take them before closing.
    const c = connId;
    const db = tabDatabase();
    app.modal = null;
    if (reveal) {
      void app.reveal(c, db, hit.schema, hit.table, hit.column);
    } else {
      app.openTable(c, db, { schema: hit.schema, table: hit.table }, hit.column ?? null);
    }
  }

  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      app.modal = null;
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      active = Math.min(hits.length - 1, active + 1);
      scrollActive();
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      active = Math.max(0, active - 1);
      scrollActive();
    } else if (e.key === "PageDown") {
      e.preventDefault();
      active = Math.min(hits.length - 1, active + 10);
      scrollActive();
    } else if (e.key === "PageUp") {
      e.preventDefault();
      active = Math.max(0, active - 10);
      scrollActive();
    } else if (e.key === "Enter") {
      e.preventDefault();
      choose(hits[active], e.metaKey || e.ctrlKey);
    } else if (e.key.toLowerCase() === "r" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void load(true);
    }
  }

  function scrollActive() {
    tick().then(() => list?.querySelector(".hit.active")?.scrollIntoView({ block: "nearest" }));
  }

  function parts(text: string, positions: number[]) {
    const set = new Set(positions);
    const out: { s: string; m: boolean }[] = [];
    for (let i = 0; i < text.length; i++) {
      const m = set.has(i);
      if (out.length && out[out.length - 1].m === m) out[out.length - 1].s += text[i];
      else out.push({ s: text[i], m });
    }
    return out;
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="scrim" {@attach modalFocus} onmousedown={(e) => e.target === e.currentTarget && (app.modal = null)} onkeydown={onKey}>
  <div class="sheet search" style="width: min(680px, 92vw)">
    <div class="inputrow">
      <Icon name="search" size={16} />
      <input bind:this={input} bind:value={query} placeholder="Search tables and columns" spellcheck="false" autocomplete="off" />
      {#if conn}
        <span class="scope">
          {#if conn.color}<span class="tag-dot tag-{conn.color}" style="background: var(--tag)"></span>{/if}
          {conn.name}{database && conn.engine !== "mysql" ? ` / ${database}` : ""}
        </span>
      {/if}
    </div>
    <div class="list" bind:this={list}>
      {#if loading}
        <div class="msg muted"><span class="spinner"></span> Loading schema…</div>
      {:else if error}
        <div class="msg error-text">{error}</div>
      {:else if !query.trim()}
        <div class="msg faint">
          {tableCount.toLocaleString()} tables, {(items.length - tableCount).toLocaleString()} columns. Type a table or column name; use <span class="mono">table.col</span>
          to narrow.
        </div>
      {:else if hits.length === 0}
        <div class="msg faint">Nothing matches “{query}”</div>
      {:else}
        {#each hits as hit, i (hit.kind + hit.text + hit.schema)}
          <!-- svelte-ignore a11y_click_events_have_key_events -->
          <div class="hit" class:active={i === active} role="option" aria-selected={i === active} tabindex="-1" onmouseenter={() => (active = i)} onclick={(e) => choose(hit, e.metaKey)}>
            <span class="ico {hit.kind}"><Icon name={hit.kind === "column" ? "column" : hit.kind} size={13} /></span>
            <span class="name">
              {#each parts(hit.text, hit.positions) as p}{#if p.m}<b>{p.s}</b>{:else}{p.s}{/if}{/each}
            </span>
            <span class="meta">{hit.kind === "column" ? `${hit.typeName ?? ""} · ${hit.schema}` : hit.kind === "view" ? `view · ${hit.schema}` : hit.schema}</span>
          </div>
        {/each}
      {/if}
    </div>
    <div class="foot faint">
      <span><kbd>↩</kbd> open data</span>
      <span><kbd>{keyLabel("Mod+Enter")}</kbd> show in explorer</span>
      <span><kbd>{keyLabel("Mod+R")}</kbd> reload schema</span>
    </div>
  </div>
</div>

<style>
  .search {
    max-height: min(560px, calc(100vh - 120px));
  }
  .inputrow {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 14px;
    border-bottom: 1px solid var(--border);
    color: var(--text-muted);
  }
  .inputrow input {
    flex: 1;
    border: none;
    box-shadow: none;
    background: transparent;
    font-size: 16px;
    padding: 4px 0;
    color: var(--text);
  }
  .scope {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    white-space: nowrap;
  }
  .list {
    overflow: auto;
    padding: 4px;
    min-height: 80px;
  }
  .msg {
    padding: 14px;
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .hit {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 10px;
    border-radius: 5px;
    height: 28px;
  }
  .hit.active {
    background: var(--accent);
    color: var(--accent-text);
  }
  .hit.active .meta,
  .hit.active .ico {
    color: var(--accent-text);
  }
  .name {
    font-family: var(--font-mono);
    font-size: 12.5px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .name b {
    font-weight: 700;
    text-decoration: underline;
    text-decoration-thickness: 1px;
    text-underline-offset: 2px;
  }
  .meta {
    margin-left: auto;
    color: var(--text-faint);
    font-size: 12px;
    white-space: nowrap;
    padding-left: 12px;
  }
  .ico {
    display: flex;
    color: var(--text-muted);
  }
  .ico.table {
    color: var(--accent);
  }
  .ico.view {
    color: var(--tag-purple);
  }
  .foot {
    display: flex;
    gap: 16px;
    padding: 7px 14px;
    border-top: 1px solid var(--border);
    font-size: 12px;
  }
</style>
