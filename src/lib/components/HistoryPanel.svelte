<script lang="ts">
  import { modalFocus } from "../modal";
  import { onMount, tick } from "svelte";
  import { call, errorMessage } from "../ipc";
  import { app, type ConsoleTab } from "../state.svelte";
  import type { HistoryEntry } from "../types";
  import { keyLabel } from "../sql";
  import Icon from "./Icon.svelte";

  let { onInsert }: { onInsert: (tab: ConsoleTab, sql: string) => void } = $props();

  let query = $state("");
  let onlyThis = $state(false);
  let entries = $state<HistoryEntry[]>([]);
  let active = $state(0);
  let error = $state<string | null>(null);
  let input: HTMLInputElement;
  let list = $state<HTMLDivElement | null>(null);
  const current = $derived(app.activeTab);

  onMount(() => {
    input.focus();
    void load();
  });

  async function load() {
    try {
      entries = await call<HistoryEntry[]>("history_list", {
        query,
        connId: onlyThis && current ? current.connId : null,
        limit: 300,
      });
      active = 0;
      error = null;
    } catch (e) {
      error = errorMessage(e);
    }
  }

  let timer: ReturnType<typeof setTimeout> | undefined;
  function onInput() {
    clearTimeout(timer);
    timer = setTimeout(load, 120);
  }

  function choose(entry: HistoryEntry | undefined, newTab: boolean) {
    if (!entry) return;
    app.modal = null;
    const tab = app.activeTab;
    if (!newTab && tab?.kind === "console" && tab.connId === entry.connectionId) {
      onInsert(tab, entry.sql);
      return;
    }
    if (!app.connection(entry.connectionId)) {
      app.flash("That connection no longer exists", true);
      return;
    }
    app.openConsole(entry.connectionId, entry.database, entry.sql);
  }

  async function clear() {
    await call("history_clear");
    await load();
  }

  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      app.modal = null;
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      active = Math.min(entries.length - 1, active + 1);
      tick().then(() => list?.querySelector(".entry.active")?.scrollIntoView({ block: "nearest" }));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      active = Math.max(0, active - 1);
      tick().then(() => list?.querySelector(".entry.active")?.scrollIntoView({ block: "nearest" }));
    } else if (e.key === "Enter") {
      e.preventDefault();
      choose(entries[active], e.metaKey || e.ctrlKey);
    }
  }

  const STAGE: Record<string, string> = {
    check: "before contacting the server",
    connect: "while connecting",
    run: "while running",
  };

  function when(at: number) {
    const d = new Date(at);
    const today = new Date();
    return d.toDateString() === today.toDateString() ? d.toLocaleTimeString() : d.toLocaleString();
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="scrim" {@attach modalFocus} onmousedown={(e) => e.target === e.currentTarget && (app.modal = null)} onkeydown={onKey}>
  <div class="sheet" style="width: min(860px, 94vw); height: min(620px, calc(100vh - 120px))">
    <div class="inputrow">
      <Icon name="history" size={16} />
      <input bind:this={input} bind:value={query} oninput={onInput} placeholder="Search query history" spellcheck="false" />
      <label class="only"><input type="checkbox" bind:checked={onlyThis} onchange={load} /> this connection</label>
      <button class="ghost" onclick={clear}>Clear</button>
    </div>
    <div class="list" bind:this={list}>
      {#if error}<div class="msg error-text">{error}</div>{/if}
      {#if entries.length === 0 && !error}<div class="msg faint">No queries yet</div>{/if}
      {#each entries as e, i}
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <div class="entry" class:active={i === active} role="option" aria-selected={i === active} tabindex="-1" onmouseenter={() => (active = i)} onclick={(ev) => choose(e, ev.metaKey)}>
          <div class="meta">
            <span class:bad={!e.ok}>{e.ok ? "✓" : "✕"}</span>
            <span>{when(e.at)}</span>
            <span>{e.connectionName}{e.database ? ` / ${e.database}` : ""}</span>
            <span>{e.elapsedMs} ms{e.rows != null ? ` · ${e.rows.toLocaleString()} row${e.rows === 1 ? "" : "s"}` : ""}</span>
          </div>
          <pre class="sql mono">{e.sql.length > 600 ? e.sql.slice(0, 600) + "…" : e.sql}</pre>
          {#if !e.ok && e.problem}
            <div class="problem">
              <div><span class="cause">{e.problem.cause}</span> <span class="faint">{STAGE[e.problem.stage] ?? ""}</span></div>
              <pre class="err mono">{e.problem.error}</pre>
              <div class="next">{e.problem.hint}</div>
            </div>
          {/if}
        </div>
      {/each}
    </div>
    <div class="foot faint">
      <span><kbd>↩</kbd> insert into console</span>
      <span><kbd>{keyLabel("Mod+Enter")}</kbd> open in new console</span>
    </div>
  </div>
</div>

<style>
  .inputrow {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 10px 14px;
    border-bottom: 1px solid var(--border);
    color: var(--text-muted);
  }
  .inputrow > input {
    flex: 1;
    border: none;
    box-shadow: none;
    background: transparent;
    font-size: 15px;
    color: var(--text);
  }
  .only {
    font-size: 12px;
    display: flex;
    gap: 5px;
    align-items: center;
    white-space: nowrap;
  }
  .list {
    flex: 1;
    overflow: auto;
    padding: 4px;
  }
  .msg {
    padding: 14px;
  }
  .entry {
    padding: 6px 10px;
    border-radius: 6px;
    border-bottom: 1px solid var(--border);
  }
  .entry.active {
    background: var(--accent-soft);
    border-color: transparent;
  }
  .meta {
    display: flex;
    gap: 12px;
    font-size: 11.5px;
    color: var(--text-faint);
    margin-bottom: 3px;
  }
  .meta span:first-child {
    color: var(--ok);
  }
  .meta .bad {
    color: var(--danger) !important;
  }
  .sql {
    margin: 0;
    white-space: pre-wrap;
    word-break: break-word;
    max-height: 7.5em;
    overflow: hidden;
    line-height: 1.5;
  }
  .problem {
    margin: 4px 0 2px;
    padding: 4px 8px;
    border-left: 2px solid var(--danger);
    background: var(--danger-soft);
    border-radius: 0 4px 4px 0;
    font-size: 12px;
  }
  .cause {
    color: var(--danger);
    font-weight: 600;
  }
  .err {
    margin: 2px 0;
    white-space: pre-wrap;
    word-break: break-word;
    max-height: 4.5em;
    overflow: hidden;
    line-height: 1.5;
  }
  .next {
    color: var(--text-muted);
  }
  .foot {
    display: flex;
    gap: 16px;
    padding: 7px 14px;
    border-top: 1px solid var(--border);
    font-size: 12px;
  }
</style>
