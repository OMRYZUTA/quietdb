<script lang="ts">
  import { modalFocus } from "../modal";
  import { onMount, untrack } from "svelte";
  import { call, errorMessage } from "../ipc";
  import { app } from "../state.svelte";
  import { COLORS, DEFAULT_PORT, ENGINE_LABEL, type ConnectionConfig, type Engine } from "../types";

  let { config }: { config: ConnectionConfig | null } = $props();

  // The dialog edits a snapshot of the connection it was opened for.
  const initial = untrack(() => config);
  const isNew = !initial;
  let form = $state<ConnectionConfig>(
    initial
      ? { ...initial, showAllDatabases: initial.showAllDatabases ?? false }
      : {
          id: "",
          name: "",
          engine: "postgres",
          host: "localhost",
          port: 5432,
          user: "postgres",
          database: "",
          sslMode: "disable",
          readOnly: false,
          color: null,
          showSystemSchemas: false,
          showAllDatabases: false,
        },
  );
  /** null = keep the stored password. */
  let password = $state<string | null>(isNew ? "" : null);
  let testing = $state(false);
  let testResult = $state<{ ok: boolean; text: string } | null>(null);
  let saving = $state(false);
  let error = $state<string | null>(null);
  let confirmDelete = $state(false);
  let nameEl: HTMLInputElement;

  onMount(() => nameEl.focus());

  function setEngine(e: Engine) {
    if (form.port === DEFAULT_PORT[form.engine]) form.port = DEFAULT_PORT[e];
    if (form.user === "postgres" && e === "mysql") form.user = "root";
    else if (form.user === "root" && e !== "mysql") form.user = e === "cockroach" ? "root" : "postgres";
    form.engine = e;
  }

  async function test() {
    testing = true;
    testResult = null;
    try {
      const r = await call<{ version: string; elapsedMs: number }>("connection_test", { config: form, password });
      testResult = { ok: true, text: `Connected in ${r.elapsedMs} ms · ${r.version.split(/ on | \(|,/)[0]}` };
    } catch (e) {
      testResult = { ok: false, text: errorMessage(e) };
    } finally {
      testing = false;
    }
  }

  async function save() {
    error = null;
    if (!form.name.trim()) form.name = `${form.user}@${form.host}`;
    saving = true;
    try {
      const saved = await app.saveConnection({ ...form, port: Number(form.port) }, password);
      app.modal = null;
      app.flash(`Saved ${saved.name}`);
      if (isNew) {
        const node = app.tree.find((n) => n.connId === saved.id);
        if (node) {
          app.treeFocus = node.key;
          void app.toggle(node, true);
        }
      }
    } catch (e) {
      error = errorMessage(e);
    } finally {
      saving = false;
    }
  }

  async function remove() {
    if (!initial) return;
    if (!confirmDelete) {
      confirmDelete = true;
      return;
    }
    await app.deleteConnection(initial.id);
    app.modal = null;
    app.flash(`Deleted ${initial.name}`);
  }

  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      app.modal = null;
    } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey || (e.target as HTMLElement).tagName === "INPUT")) {
      e.preventDefault();
      void save();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="scrim" {@attach modalFocus} onmousedown={(e) => e.target === e.currentTarget && (app.modal = null)} onkeydown={onKey}>
  <div class="sheet" style="width: 520px">
    <div class="sheet-head">{isNew ? "New connection" : `Edit ${initial?.name}`}</div>
    <div class="sheet-body">
      <div class="engines">
        {#each Object.entries(ENGINE_LABEL) as [e, label]}
          <button class:on={form.engine === e} onclick={() => setEngine(e as Engine)}>{label}</button>
        {/each}
      </div>
      <div class="form-grid">
        <label for="c-name">Name</label>
        <input id="c-name" bind:this={nameEl} bind:value={form.name} placeholder="{form.user}@{form.host}" />

        <label for="c-host">Host</label>
        <div class="hostport">
          <input id="c-host" bind:value={form.host} spellcheck="false" />
          <input aria-label="Port" type="number" bind:value={form.port} style="width: 84px" />
        </div>

        <label for="c-user">User</label>
        <input id="c-user" bind:value={form.user} spellcheck="false" autocomplete="off" />

        <label for="c-pass">Password</label>
        <div class="pw">
          <input
            id="c-pass"
            type="password"
            value={password ?? ""}
            placeholder={password === null ? "•••••• saved in Keychain" : ""}
            oninput={(e) => (password = (e.target as HTMLInputElement).value)}
            autocomplete="off"
          />
          {#if !isNew && password !== null}
            <button class="ghost small" title="Keep the saved password" onclick={() => (password = null)}>Keep saved</button>
          {/if}
        </div>

        <label for="c-db">{form.engine === "mysql" ? "Default schema" : "Database"}</label>
        <input id="c-db" bind:value={form.database} placeholder={form.engine === "mysql" ? "optional" : "default: same as user"} spellcheck="false" />

        <label for="c-ssl">TLS</label>
        <select id="c-ssl" bind:value={form.sslMode}>
          <option value="disable">Off</option>
          <option value="require">Required (no certificate check)</option>
          <option value="verify-full">Required, verify certificate</option>
        </select>

        <span class="lbl">Color</span>
        <div class="colors" role="radiogroup" aria-label="Color tag">
          <button class="swatch none" class:on={!form.color} title="No color" aria-label="No color" onclick={() => (form.color = null)}></button>
          {#each COLORS as c}
            <button class="swatch tag-{c}" class:on={form.color === c} title={c} aria-label={c} onclick={() => (form.color = c)}></button>
          {/each}
        </div>

        <span></span>
        <label class="check"><input type="checkbox" bind:checked={form.readOnly} /> Read-only <span class="faint">(blocks writes, edits and imports)</span></label>

        <span></span>
        <label class="check"><input type="checkbox" bind:checked={form.showSystemSchemas} /> Show system schemas</label>

        <span></span>
        <label class="check" class:off={!form.database.trim()}>
          <input type="checkbox" bind:checked={form.showAllDatabases} disabled={!form.database.trim()} />
          Show all {form.engine === "mysql" ? "schemas" : "databases"}
          <span class="faint">{form.database.trim() ? "(not just the one above)" : `(no ${form.engine === "mysql" ? "schema" : "database"} set)`}</span>
        </label>
      </div>

      {#if testResult}
        <div class="result" class:bad={!testResult.ok}>{testResult.text}</div>
      {/if}
      {#if error}
        <div class="result bad">{error}</div>
      {/if}
    </div>
    <div class="sheet-foot">
      {#if !isNew}
        <button class="danger" onclick={remove}>{confirmDelete ? "Click again to delete" : "Delete"}</button>
      {/if}
      <button onclick={test} disabled={testing}>{testing ? "Testing…" : "Test"}</button>
      <span style="flex: 1"></span>
      <button onclick={() => (app.modal = null)}>Cancel</button>
      <button class="primary" onclick={save} disabled={saving}>Save</button>
    </div>
  </div>
</div>

<style>
  .engines {
    display: flex;
    gap: 0;
    margin: 0 0 14px 132px;
  }
  .engines button {
    border-radius: 0;
    margin-left: -1px;
    padding: 3px 12px;
  }
  .engines button:first-child {
    border-radius: 5px 0 0 5px;
    margin-left: 0;
  }
  .engines button:last-child {
    border-radius: 0 5px 5px 0;
  }
  .engines button.on {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-text);
    position: relative;
  }
  .hostport,
  .pw {
    display: flex;
    gap: 6px;
  }
  .hostport input:first-child,
  .pw input {
    flex: 1;
  }
  button.small {
    font-size: 12px;
    color: var(--accent);
  }
  .lbl {
    color: var(--text-muted);
    text-align: right;
  }
  .colors {
    display: flex;
    gap: 8px;
    align-items: center;
  }
  .swatch {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    padding: 0;
    background: var(--tag);
    border: 2px solid transparent;
    outline: none;
  }
  .swatch.none {
    background: transparent;
    border: 1.5px dashed var(--border-strong);
  }
  .swatch.on {
    box-shadow: 0 0 0 2px var(--bg-raised), 0 0 0 4px var(--tag, var(--text-muted));
  }
  .colors .swatch:hover:not(:disabled) {
    background: var(--tag);
    filter: brightness(1.12);
  }
  .colors .swatch.none:hover:not(:disabled) {
    background: var(--bg-hover);
    filter: none;
  }
  .check {
    text-align: left !important;
    color: var(--text) !important;
    display: flex;
    gap: 6px;
    align-items: center;
  }
  .check.off {
    color: var(--text-muted) !important;
  }
  .result {
    margin-top: 14px;
    padding: 8px 10px;
    border-radius: 6px;
    background: var(--new-bg);
    color: var(--ok);
    white-space: pre-wrap;
    user-select: text;
    -webkit-user-select: text;
    word-break: break-word;
  }
  .result.bad {
    background: var(--danger-soft);
    color: var(--danger);
  }
</style>
