<script lang="ts">
  // Edits the note about the team's entities that the Ask tab sends along with
  // every question. The file lives in the app's data folder.
  import { onMount } from "svelte";
  import { call, errorMessage } from "../ipc";
  import { modalFocus } from "../modal";
  import { keyLabel } from "../sql";
  import { app } from "../state.svelte";
  import type { AskContext } from "../types";

  let text = $state("");
  let path = $state("");
  let edited = $state(false);
  let loaded = $state(false);
  let error = $state<string | null>(null);
  let busy = $state(false);

  onMount(async () => {
    try {
      const c = await call<AskContext>("ai_context_get");
      text = c.text;
      path = c.path;
      edited = c.edited;
      loaded = true;
    } catch (e) {
      error = errorMessage(e);
    }
  });

  async function save() {
    if (busy || !loaded) return;
    busy = true;
    try {
      await call<AskContext>("ai_context_save", { text });
      app.flash("Saved the shop note");
      app.modal = null;
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  async function reset() {
    if (busy) return;
    busy = true;
    try {
      const c = await call<AskContext>("ai_context_reset");
      text = c.text;
      edited = c.edited;
    } catch (e) {
      error = errorMessage(e);
    } finally {
      busy = false;
    }
  }

  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      app.modal = null;
    } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      void save();
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="scrim" {@attach modalFocus} onmousedown={(e) => e.target === e.currentTarget && (app.modal = null)} onkeydown={onKey}>
  <div class="sheet" style="width: min(820px, 94vw)">
    <div class="sheet-head">Context for the Ask tab: shop.md</div>
    <div class="sheet-body">
      <p class="muted" style="margin: 0 0 8px">
        Sent with every question so the AI knows what the team's tables mean. Markdown; keep it short.
        {#if path}<span class="faint mono">{path}</span>{/if}
      </p>
      <textarea bind:value={text} rows="22" spellcheck="false" disabled={!loaded}></textarea>
      {#if error}<p class="error-text">{error}</p>{/if}
    </div>
    <div class="sheet-foot">
      <button onclick={reset} disabled={busy || !edited} title="Restore the note that ships with the app">Reset to shipped note</button>
      <span style="flex: 1"></span>
      <button onclick={() => (app.modal = null)}>Cancel</button>
      <button class="primary" onclick={save} disabled={busy || !loaded}>Save <span class="faint">{keyLabel("Mod+Enter")}</span></button>
    </div>
  </div>
</div>

<style>
  textarea {
    width: 100%;
    font-family: var(--font-mono);
    font-size: 12.5px;
    line-height: 1.5;
    resize: vertical;
    box-sizing: border-box;
  }
</style>
