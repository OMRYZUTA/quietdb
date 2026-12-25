<script lang="ts">
  import { tick } from "svelte";
  import { app, type TreeNode } from "../state.svelte";
  import { friendlyIdent, keyLabel } from "../sql";
  import ContextMenu, { type MenuItem } from "./ContextMenu.svelte";
  import Icon from "./Icon.svelte";

  let el: HTMLDivElement;
  let menu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);

  interface Flat {
    node: TreeNode;
    depth: number;
    parent: TreeNode | null;
  }

  const flat = $derived.by(() => {
    const out: Flat[] = [];
    const walk = (nodes: TreeNode[], depth: number, parent: TreeNode | null) => {
      for (const n of nodes) {
        out.push({ node: n, depth, parent });
        if (n.expanded && n.children) walk(n.children, depth + 1, n);
      }
    };
    walk(app.tree, 0, null);
    return out;
  });

  const ICON: Record<string, string> = {
    connection: "server",
    database: "database",
    schema: "schema",
    table: "table",
    view: "view",
    column: "column",
    indexes: "index",
    index: "index",
    info: "x",
  };

  function leaf(n: TreeNode) {
    return n.kind === "column" || n.kind === "index" || n.kind === "info";
  }

  function focusNode(key: string) {
    app.treeFocus = key;
    tick().then(() => el.querySelector(`[data-key="${CSS.escape(key)}"]`)?.scrollIntoView({ block: "nearest" }));
  }

  function databaseOf(n: TreeNode): string {
    const conn = app.connection(n.connId);
    if (conn?.engine === "mysql") return n.schema ?? "";
    return n.database;
  }

  function activate(n: TreeNode) {
    if (n.kind === "table" || n.kind === "view") {
      app.openTable(n.connId, n.database, { schema: n.schema!, table: n.table! });
    } else if (n.kind === "column") {
      app.openTable(n.connId, n.database, { schema: n.schema!, table: n.table! }, n.label);
    } else {
      void app.toggle(n);
    }
  }

  function newConsole(n: TreeNode) {
    app.openConsole(n.connId, databaseOf(n));
  }

  function onKey(e: KeyboardEvent) {
    const i = flat.findIndex((f) => f.node.key === app.treeFocus);
    const cur = flat[i];
    const mod = e.metaKey || e.ctrlKey;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      const next = flat[Math.min(flat.length - 1, i + 1)];
      if (next) focusNode(next.node.key);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      const prev = flat[Math.max(0, i - 1)];
      if (prev) focusNode(prev.node.key);
    } else if (!cur) {
      if (flat[0]) focusNode(flat[0].node.key);
    } else if (e.key === "ArrowRight") {
      e.preventDefault();
      if (leaf(cur.node)) return;
      if (!cur.node.expanded) void app.toggle(cur.node, true);
      else if (cur.node.children?.[0]) focusNode(cur.node.children[0].key);
    } else if (e.key === "ArrowLeft") {
      e.preventDefault();
      if (cur.node.expanded && !leaf(cur.node)) void app.toggle(cur.node, false);
      else if (cur.parent) focusNode(cur.parent.key);
    } else if (e.key === "Enter" && !mod) {
      e.preventDefault();
      activate(cur.node);
    } else if ((mod && e.key.toLowerCase() === "r") || e.key === "F5") {
      e.preventDefault();
      void app.refresh(cur.node);
    } else if (mod && e.key.toLowerCase() === "t") {
      e.preventDefault();
      e.stopPropagation();
      newConsole(cur.node);
    } else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      e.preventDefault();
      const r = el.querySelector(`[data-key="${CSS.escape(cur.node.key)}"]`)?.getBoundingClientRect();
      if (r) openMenu(cur.node, r.left + 24, r.bottom);
    }
  }

  function openMenu(n: TreeNode, x: number, y: number) {
    app.treeFocus = n.key;
    const conn = app.connection(n.connId);
    const items: MenuItem[] = [];
    if (n.kind === "table" || n.kind === "view") {
      items.push({ label: "Open Data", shortcut: "↩", action: () => activate(n) });
      items.push({
        label: "New Console",
        shortcut: keyLabel("Mod+T"),
        action: () => {
          const tab = app.openConsole(n.connId, databaseOf(n));
          const d = app.dialect(n.connId);
          tab.sql = `SELECT * FROM ${friendlyIdent(d, n.schema!)}.${friendlyIdent(d, n.table!)};`;
        },
      });
      items.push({ separator: true });
      items.push({
        label: "Export Data…",
        action: () => (app.modal = { kind: "export", connId: n.connId, database: n.database, sql: null, table: { schema: n.schema!, table: n.table! } }),
      });
      if (n.kind === "table")
        items.push({
          label: "Import CSV…",
          disabled: conn?.readOnly,
          action: () => (app.modal = { kind: "import", connId: n.connId, database: n.database, table: { schema: n.schema!, table: n.table! } }),
        });
      items.push({ separator: true });
    }
    if (n.kind === "connection" || n.kind === "database" || n.kind === "schema") {
      items.push({ label: "New Console", shortcut: keyLabel("Mod+T"), action: () => newConsole(n) });
    }
    if (!leaf(n)) items.push({ label: "Refresh", shortcut: keyLabel("Mod+R"), action: () => app.refresh(n) });
    if (n.kind === "connection") {
      items.push({ separator: true });
      items.push({ label: "Edit Connection…", action: () => (app.modal = { kind: "connection", config: conn ?? null }) });
      items.push({ label: "Disconnect", action: () => app.disconnect(n.connId) });
    }
    if (items.length === 0) return;
    menu = { x, y, items };
  }

  function onRowDown(e: MouseEvent, n: TreeNode) {
    if (e.button !== 0) return;
    app.treeFocus = n.key;
  }

  export function focus() {
    el.focus();
    if (!app.treeFocus && flat[0]) app.treeFocus = flat[0].node.key;
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div class="explorer" tabindex="0" role="tree" bind:this={el} onkeydown={onKey}>
  {#if app.tree.length === 0}
    <div class="empty">
      <p class="muted">No connections yet.</p>
      <button class="primary" onclick={() => (app.modal = { kind: "connection", config: null })}>Add a connection</button>
    </div>
  {/if}
  {#each flat as { node, depth } (node.key)}
    {@const conn = node.kind === "connection" ? app.connection(node.connId) : null}
    <div
      class="row"
      class:focused={app.treeFocus === node.key}
      data-key={node.key}
      role="treeitem"
      aria-selected={app.treeFocus === node.key}
      aria-level={depth + 1}
      aria-expanded={leaf(node) ? undefined : node.expanded}
      tabindex="-1"
      style="padding-left:{6 + depth * 14}px"
      onmousedown={(e) => onRowDown(e, node)}
      ondblclick={() => activate(node)}
      oncontextmenu={(e) => {
        e.preventDefault();
        openMenu(node, e.clientX, e.clientY);
      }}
      onkeydown={() => {}}
    >
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <span
        class="chev"
        class:open={node.expanded}
        class:hidden={leaf(node)}
        role="presentation"
        onclick={(e) => {
          e.stopPropagation();
          void app.toggle(node);
        }}
      >
        <Icon name="chevron" size={11} />
      </span>
      {#if conn}
        <span class="tag-dot {conn.color ? `tag-${conn.color}` : ''}" style="background: {conn.color ? 'var(--tag)' : 'var(--border-strong)'}"></span>
      {:else}
        <span class="ico {node.kind}" class:pk={node.pk}><Icon name={node.pk && node.kind === "column" ? "key" : ICON[node.kind]} size={13} /></span>
      {/if}
      <span class="label" class:conn={node.kind === "connection"}>{node.label}</span>
      {#if conn?.readOnly}<span class="ro" title="Read-only"><Icon name="lock" size={11} /></span>{/if}
      {#if node.detail}<span class="detail">{node.detail}</span>{/if}
      {#if node.loading}<span class="spinner"></span>{/if}
    </div>
    {#if node.error && !node.loading}
      <div class="err" style="padding-left:{26 + depth * 14}px" title={node.error}>{node.error}</div>
    {/if}
    {#if node.expanded && node.children && node.children.length === 0 && !leaf(node)}
      <div class="none" style="padding-left:{34 + depth * 14}px">empty</div>
    {/if}
  {/each}
</div>

{#if menu}
  <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={() => { menu = null; el.focus(); }} />
{/if}

<style>
  .explorer {
    height: 100%;
    overflow: auto;
    outline: none;
    padding: 4px 0 12px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 5px;
    height: 24px;
    padding-right: 8px;
    white-space: nowrap;
    border-radius: 5px;
    margin: 0 6px;
  }
  .row:hover {
    background: var(--bg-hover);
  }
  .row.focused {
    background: var(--bg-active);
  }
  .explorer:focus .row.focused {
    background: var(--accent);
    color: var(--accent-text);
  }
  .explorer:focus .row.focused .detail,
  .explorer:focus .row.focused .ico,
  .explorer:focus .row.focused .chev,
  .explorer:focus .row.focused .ro {
    color: var(--accent-text);
  }
  .chev {
    width: 14px;
    display: flex;
    justify-content: center;
    color: var(--text-faint);
    transition: transform 0.12s;
    flex: none;
  }
  .chev.open {
    transform: rotate(90deg);
  }
  .chev.hidden {
    visibility: hidden;
  }
  .ico {
    color: var(--text-muted);
    display: flex;
  }
  .ico.table {
    color: var(--accent);
  }
  .ico.view {
    color: var(--tag-purple);
  }
  .ico.schema,
  .ico.database {
    color: var(--warn);
  }
  .ico.pk {
    color: var(--tag-yellow);
  }
  .label {
    overflow: hidden;
    text-overflow: ellipsis;
    flex: 0 1 auto;
    min-width: 24px;
  }
  .label.conn {
    font-weight: 600;
  }
  .detail {
    color: var(--text-faint);
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
    flex: 0 1000 auto;
  }
  .ro {
    color: var(--text-muted);
    display: flex;
  }
  .err {
    color: var(--danger);
    font-size: 12px;
    padding: 2px 10px;
    white-space: normal;
    word-break: break-word;
  }
  .none {
    color: var(--text-faint);
    font-size: 12px;
    height: 22px;
    line-height: 22px;
    font-style: italic;
  }
  .empty {
    padding: 24px 16px;
    text-align: center;
  }
</style>
