<script lang="ts">
  import { onMount, tick } from "svelte";
  import { inTauri, errorMessage } from "./lib/ipc";
  import { keyLabel } from "./lib/sql";
  import { app, tabPendingCount, type ConsoleTab, type Tab } from "./lib/state.svelte";
  import { ENGINE_LABEL } from "./lib/types";
  import ConnectionDialog from "./lib/components/ConnectionDialog.svelte";
  import AskView from "./lib/components/AskView.svelte";
  import AskContextDialog from "./lib/components/AskContextDialog.svelte";
  import ContextMenu, { type MenuItem } from "./lib/components/ContextMenu.svelte";
  import ConsoleView from "./lib/components/ConsoleView.svelte";
  import Explorer from "./lib/components/Explorer.svelte";
  import ExportDialog from "./lib/components/ExportDialog.svelte";
  import HistoryPanel from "./lib/components/HistoryPanel.svelte";
  import Icon from "./lib/components/Icon.svelte";
  import ImportDialog from "./lib/components/ImportDialog.svelte";
  import SearchEverywhere from "./lib/components/SearchEverywhere.svelte";
  import Shortcuts from "./lib/components/Shortcuts.svelte";
  import TableView from "./lib/components/TableView.svelte";

  let explorer = $state<Explorer | null>(null);
  let consoles: Record<string, ConsoleView> = $state({});
  let sidebarW = $state(Number(localStorageGet("quietdb.sidebar") ?? 280));
  let loadError = $state<string | null>(null);
  let tabMenu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);

  function localStorageGet(k: string): string | null {
    try {
      return localStorage.getItem(k);
    } catch {
      return null;
    }
  }

  onMount(async () => {
    try {
      await app.loadConnections();
      app.restore();
    } catch (e) {
      loadError = errorMessage(e);
    }
    await tick();
    if (app.tabs.length === 0) explorer?.focus();
  });

  /** Picks up connections added or changed outside the app. */
  function reloadConnections() {
    if (loadError) return;
    app.loadConnections().catch((e) => app.flash(errorMessage(e), true));
  }

  /** The connection the user is working with: active tab, else explorer focus, else the first. */
  function currentScope(): { connId: string; database: string } | null {
    const t = app.activeTab;
    if (t) return { connId: t.connId, database: t.database };
    const key = app.treeFocus;
    const node = key ? findNode(key) : null;
    if (node) {
      const conn = app.connection(node.connId);
      return { connId: node.connId, database: conn?.engine === "mysql" ? (node.schema ?? "") : node.database };
    }
    const first = app.connections[0];
    return first ? { connId: first.id, database: "" } : null;
  }

  function findNode(key: string) {
    const walk = (nodes: typeof app.tree): (typeof app.tree)[number] | null => {
      for (const n of nodes) {
        if (n.key === key) return n;
        if (n.children) {
          const f = walk(n.children);
          if (f) return f;
        }
      }
      return null;
    };
    return walk(app.tree);
  }

  async function searchScope() {
    const s = currentScope();
    if (!s) {
      app.flash("Add a connection first", true);
      return;
    }
    let database = s.database;
    const conn = app.connection(s.connId);
    if (conn && conn.engine !== "mysql" && !database) database = conn.database;
    app.modal = { kind: "search", connId: s.connId, database };
  }

  function newConsole() {
    const s = currentScope();
    if (!s) {
      app.modal = { kind: "connection", config: null };
      return;
    }
    const conn = app.connection(s.connId);
    app.openConsole(s.connId, conn?.engine === "mysql" ? s.database || conn.database : s.database);
  }

  function focusMain() {
    const el = document.querySelector<HTMLElement>(".tabbody:not(.hidden) .cm-content, .tabbody:not(.hidden) .grid");
    el?.focus();
  }

  function exportActive() {
    const t = app.activeTab;
    if (!t) return;
    if (t.kind === "table") app.modal = { kind: "export", connId: t.connId, database: t.database, sql: null, table: t.table };
    else if (t.kind === "ask") {
      const r = t.queryResult;
      if (r) app.modal = { kind: "export", connId: t.connId, database: t.database, sql: r.sql, table: null };
      else app.flash("Run the query first", true);
    } else {
      const r = t.results[t.activeResult];
      if (r) app.modal = { kind: "export", connId: t.connId, database: t.database, sql: r.sql, table: null };
      else app.flash("Run a query first", true);
    }
  }

  function onKey(e: KeyboardEvent) {
    if (app.modal) return;
    const mod = e.metaKey || e.ctrlKey;
    const k = e.key.toLowerCase();
    const stop = () => {
      e.preventDefault();
      e.stopPropagation();
    };
    if (mod && !e.shiftKey && k === "o") {
      stop();
      void searchScope();
    } else if (mod && !e.shiftKey && k === "t") {
      stop();
      newConsole();
    } else if (mod && e.shiftKey && k === "a") {
      stop();
      newAsk();
    } else if (mod && e.altKey && (k === "w" || k === "∑")) {
      // ∑ is Option+W on a US Mac keyboard.
      stop();
      if (app.activeTabId) closeOtherTabs(app.activeTabId);
    } else if (mod && e.shiftKey && k === "w") {
      stop();
      closeAllTabs();
    } else if (mod && !e.shiftKey && k === "w") {
      stop();
      if (app.activeTabId) closeTab(app.activeTabId);
    } else if ((mod && e.shiftKey && (e.key === "]" || e.key === "}")) || (e.ctrlKey && e.key === "Tab" && !e.shiftKey)) {
      stop();
      app.cycleTab(1);
    } else if ((mod && e.shiftKey && (e.key === "[" || e.key === "{")) || (e.ctrlKey && e.key === "Tab" && e.shiftKey)) {
      stop();
      app.cycleTab(-1);
    } else if (mod && e.key === "1") {
      stop();
      explorer?.focus();
    } else if (mod && e.key === "2") {
      stop();
      focusMain();
    } else if (mod && !e.shiftKey && k === "y") {
      stop();
      app.modal = { kind: "history" };
    } else if (mod && e.shiftKey && k === "n") {
      stop();
      app.modal = { kind: "connection", config: null };
    } else if (mod && e.shiftKey && k === "e") {
      stop();
      exportActive();
    } else if (mod && e.shiftKey && (e.key === "/" || e.key === "?")) {
      stop();
      app.modal = { kind: "shortcuts" };
    }
  }

  function closeTab(id: string) {
    app.requestClose([id]);
    tick().then(focusMain);
  }

  function closeOtherTabs(id: string) {
    app.closeOtherTabs(id);
    tick().then(focusMain);
  }

  function closeAllTabs() {
    app.closeAllTabs();
    tick().then(focusMain);
  }

  function openTabMenu(e: MouseEvent, t: Tab) {
    e.preventDefault();
    tabMenu = {
      x: e.clientX,
      y: e.clientY,
      items: [
        { label: "Close Tab", shortcut: keyLabel("Mod+W"), action: () => closeTab(t.id) },
        { label: "Close Other Tabs", shortcut: keyLabel("Alt+Mod+W"), action: () => closeOtherTabs(t.id), disabled: app.tabs.length < 2 },
        { label: "Close All Tabs", shortcut: keyLabel("Shift+Mod+W"), action: closeAllTabs },
      ],
    };
  }

  function tabPending(t: Tab) {
    return tabPendingCount(t) > 0;
  }

  function newAsk() {
    const s = currentScope();
    if (!s) {
      app.modal = { kind: "connection", config: null };
      return;
    }
    const conn = app.connection(s.connId);
    app.openAsk(s.connId, conn?.engine === "mysql" ? s.database || conn.database : s.database);
  }

  function startSidebarDrag(e: MouseEvent) {
    e.preventDefault();
    const move = (m: MouseEvent) => (sidebarW = Math.min(560, Math.max(180, m.clientX)));
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      try {
        localStorage.setItem("quietdb.sidebar", String(sidebarW));
      } catch {
        // not persisted
      }
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  }

  function insertIntoConsole(tab: ConsoleTab, sql: string) {
    app.activeTabId = tab.id;
    tick().then(() => consoles[tab.id]?.insertSql(sql));
  }

  const active = $derived(app.activeTab);
  const activeConn = $derived(active ? app.connection(active.connId) : null);
</script>

<svelte:window onkeydown={onKey} onbeforeunload={() => app.persist()} onfocus={reloadConnections} />

<div class="app" class:tauri={inTauri} style="--sidebar-w: {sidebarW}px">
  <header class="titlebar" data-tauri-drag-region>
    <div class="side-head" data-tauri-drag-region>
      <span class="brand" data-tauri-drag-region>QuietDB</span>
      <span class="grow" data-tauri-drag-region></span>
      <button class="icon" title="Search tables and columns ({keyLabel('Mod+O')})" onclick={searchScope}><Icon name="search" /></button>
      <button class="icon" title="New connection ({keyLabel('Shift+Mod+N')})" onclick={() => (app.modal = { kind: "connection", config: null })}><Icon name="plus" /></button>
    </div>
    <div class="tabs" data-tauri-drag-region>
      {#each app.tabs as t (t.id)}
        {@const c = app.connection(t.connId)}
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <div
          class="tab {c?.color ? `tag-${c.color}` : ''}"
          class:on={t.id === app.activeTabId}
          class:tagged={!!c?.color}
          role="tab"
          tabindex="-1"
          aria-selected={t.id === app.activeTabId}
          title="{c?.name ?? ''}{t.database ? ` / ${t.database}` : ''}{t.kind === 'table' ? ` / ${t.table.schema}.${t.table.table}` : ''}"
          onmousedown={(e) => {
            if (e.button === 1) {
              e.preventDefault();
              closeTab(t.id);
            } else if (e.button === 0) app.activeTabId = t.id;
          }}
          oncontextmenu={(e) => openTabMenu(e, t)}
        >
          <Icon name={t.kind === "console" ? "console" : t.kind === "ask" ? "spark" : "table"} size={12} />
          <span class="tlabel">{t.title}</span>
          {#if t.running}<span class="spinner small"></span>{/if}
          {#if tabPending(t)}<span class="pdot" title="Unsubmitted changes"></span>{/if}
          <button
            class="close"
            title="Close ({keyLabel('Mod+W')})"
            onmousedown={(e) => e.stopPropagation()}
            onclick={(e) => {
              e.stopPropagation();
              closeTab(t.id);
            }}><Icon name="x" size={10} /></button
          >
        </div>
      {/each}
      <button class="icon newtab" title="New console ({keyLabel('Mod+T')})" onclick={newConsole}><Icon name="plus" size={12} /></button>
      <button class="icon newtab" title="Ask in words ({keyLabel('Shift+Mod+A')})" onclick={newAsk}><Icon name="spark" size={12} /></button>
      <span class="grow" data-tauri-drag-region></span>
    </div>
  </header>

  <div class="body">
    <aside class="sidebar">
      <Explorer bind:this={explorer} />
    </aside>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="sizer" onmousedown={startSidebarDrag}></div>
    <main class="main">
      {#if loadError}
        <div class="welcome"><p class="error-text">{loadError}</p></div>
      {/if}
      {#each app.tabs as t (t.id)}
        <div class="tabbody" class:hidden={t.id !== app.activeTabId}>
          {#if t.kind === "console"}
            <ConsoleView tab={t} bind:this={consoles[t.id]} />
          {:else if t.kind === "ask"}
            <AskView tab={t} />
          {:else}
            <TableView tab={t} />
          {/if}
        </div>
      {/each}
      {#if app.tabs.length === 0 && !loadError}
        <div class="welcome">
          <div class="hints">
            <div><span>Search tables and columns</span><kbd>{keyLabel("Mod+O")}</kbd></div>
            <div><span>New console</span><kbd>{keyLabel("Mod+T")}</kbd></div>
            <div><span>Ask in words</span><kbd>{keyLabel("Shift+Mod+A")}</kbd></div>
            <div><span>New connection</span><kbd>{keyLabel("Shift+Mod+N")}</kbd></div>
            <div><span>Query history</span><kbd>{keyLabel("Mod+Y")}</kbd></div>
            <div><span>All shortcuts</span><kbd>{keyLabel("Shift+Mod+/")}</kbd></div>
          </div>
        </div>
      {/if}
    </main>
  </div>

  <footer class="status">
    {#if activeConn}
      <span class="conn {activeConn.color ? `tag-${activeConn.color}` : ''}" class:tagged={!!activeConn.color}>
        {#if activeConn.color}<span class="tag-dot" style="background: var(--tag)"></span>{/if}
        {activeConn.name}
        <span class="faint">{ENGINE_LABEL[activeConn.engine]}{active?.database ? ` · ${active.database}` : ""}</span>
        {#if activeConn.readOnly}<span class="ro"><Icon name="lock" size={10} /> read-only</span>{/if}
      </span>
    {/if}
    <span class="msg" class:err={app.statusError} title={app.status}>{app.status}</span>
    <span class="grow"></span>
    <button
      class="icon report"
      title="Save a report of recent problems (cause, next step, timings), what is running and the connections without passwords, then open it"
      onclick={() => app.reportIssue()}><Icon name="alert" size={12} /> Report issue</button
    >
    <span class="faint hint">{keyLabel("Shift+Mod+/")} shortcuts</span>
  </footer>
</div>

{#if tabMenu}
  <ContextMenu x={tabMenu.x} y={tabMenu.y} items={tabMenu.items} onClose={() => (tabMenu = null)} />
{/if}

{#if app.modal?.kind === "connection"}
  <ConnectionDialog config={app.modal.config} />
{:else if app.modal?.kind === "search"}
  <SearchEverywhere connId={app.modal.connId} database={app.modal.database} />
{:else if app.modal?.kind === "askContext"}
  <AskContextDialog />
{:else if app.modal?.kind === "history"}
  <HistoryPanel onInsert={insertIntoConsole} />
{:else if app.modal?.kind === "shortcuts"}
  <Shortcuts />
{:else if app.modal?.kind === "export"}
  <ExportDialog connId={app.modal.connId} database={app.modal.database} sql={app.modal.sql} table={app.modal.table} />
{:else if app.modal?.kind === "import"}
  <ImportDialog connId={app.modal.connId} database={app.modal.database} table={app.modal.table} />
{/if}

<style>
  .app {
    display: grid;
    grid-template-rows: var(--titlebar-h) 1fr var(--status-h);
    height: 100%;
  }
  .titlebar {
    display: flex;
    background: var(--bg-side);
    border-bottom: 1px solid var(--border);
    min-width: 0;
  }
  .side-head {
    width: var(--sidebar-w);
    flex: none;
    display: flex;
    align-items: center;
    gap: 2px;
    padding: 0 8px 0 14px;
    border-right: 1px solid var(--border);
  }
  .tauri .side-head {
    padding-left: 80px;
  }
  .brand {
    font-weight: 700;
    letter-spacing: -0.01em;
    color: var(--text-muted);
  }
  .grow {
    flex: 1;
    align-self: stretch;
  }
  .tabs {
    flex: 1;
    display: flex;
    align-items: flex-end;
    gap: 1px;
    padding: 0 6px;
    min-width: 0;
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: none;
  }
  .tabs::-webkit-scrollbar {
    display: none;
  }
  .tab {
    display: flex;
    align-items: center;
    gap: 6px;
    height: 30px;
    padding: 0 6px 0 10px;
    border-radius: 7px 7px 0 0;
    color: var(--text-muted);
    max-width: 220px;
    min-width: 0;
    flex: none;
    position: relative;
  }
  .tab:hover {
    background: var(--bg-hover);
  }
  .tab.on {
    background: var(--bg);
    color: var(--text);
    box-shadow: 0 -1px 0 var(--border) inset, 1px 0 0 var(--border), -1px 0 0 var(--border);
    margin-bottom: -1px;
    height: 31px;
  }
  .tab.tagged::after {
    content: "";
    position: absolute;
    left: 8px;
    right: 8px;
    top: 2px;
    height: 2px;
    border-radius: 2px;
    background: var(--tag);
  }
  .tlabel {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pdot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--warn);
    flex: none;
  }
  .close {
    border: none;
    background: transparent;
    padding: 3px;
    border-radius: 4px;
    color: var(--text-faint);
    opacity: 0;
    display: flex;
  }
  .tab:hover .close,
  .tab.on .close {
    opacity: 1;
  }
  .close:hover {
    background: var(--bg-active) !important;
    color: var(--text);
  }
  .newtab {
    align-self: center;
    margin-left: 2px;
  }
  .spinner.small {
    width: 10px;
    height: 10px;
    border-width: 1.5px;
  }
  .body {
    display: flex;
    min-height: 0;
  }
  .sidebar {
    width: var(--sidebar-w);
    flex: none;
    background: var(--bg-side);
    min-height: 0;
  }
  .sizer {
    width: 5px;
    margin-left: -3px;
    margin-right: -2px;
    cursor: col-resize;
    z-index: 2;
    border-left: 1px solid var(--border);
    background: transparent;
  }
  .main {
    flex: 1;
    min-width: 0;
    min-height: 0;
    position: relative;
  }
  .tabbody {
    position: absolute;
    inset: 0;
  }
  .tabbody.hidden {
    visibility: hidden;
    pointer-events: none;
  }
  .welcome {
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .hints {
    display: grid;
    gap: 10px;
    color: var(--text-muted);
    min-width: 280px;
  }
  .hints div {
    display: flex;
    justify-content: space-between;
    gap: 40px;
  }
  .status {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 0 10px;
    border-top: 1px solid var(--border);
    background: var(--bg-side);
    font-size: 12px;
    min-width: 0;
    white-space: nowrap;
  }
  .conn {
    display: flex;
    align-items: center;
    gap: 6px;
    font-weight: 500;
  }
  .conn.tagged {
    padding: 1px 8px;
    border-radius: 10px;
    background: color-mix(in srgb, var(--tag) 16%, transparent);
  }
  .ro {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    color: var(--warn);
    font-weight: 500;
  }
  .msg {
    color: var(--text-muted);
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .msg.err {
    color: var(--danger);
  }
  .hint {
    font-size: 11px;
  }
  .report {
    font-size: 11.5px;
  }
</style>
