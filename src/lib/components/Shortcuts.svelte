<script lang="ts">
  import { modalFocus } from "../modal";
  import { app } from "../state.svelte";
  import { keyLabel } from "../sql";

  const groups: [string, [string, string][]][] = [
    [
      "Anywhere",
      [
        ["Mod+O", "Search tables and columns"],
        ["Mod+T", "New console"],
        ["Shift+Mod+A", "New Ask tab (question in words)"],
        ["Mod+W", "Close tab"],
        ["Alt+Mod+W", "Close other tabs"],
        ["Shift+Mod+W", "Close all tabs"],
        ["Shift+Mod+]", "Next tab"],
        ["Shift+Mod+[", "Previous tab"],
        ["Mod+1", "Focus explorer"],
        ["Mod+2", "Focus editor / grid"],
        ["Mod+Y", "Query history"],
        ["Shift+Mod+N", "New connection"],
        ["Shift+Mod+E", "Export result or table"],
        ["Shift+Mod+/", "This list"],
      ],
    ],
    [
      "Console",
      [
        ["Mod+Enter", "Run statement at cursor or selection"],
        ["Shift+Mod+Enter", "Run whole script"],
        ["Mod+.", "Cancel running query"],
        ["Mod+/", "Toggle comment"],
        ["Mod+F", "Find in editor"],
      ],
    ],
    [
      "Ask tab",
      [
        ["Mod+Enter", "Ask (in the question) or run (in a query)"],
        ["Mod+.", "Cancel running query"],
      ],
    ],
    [
      "Grid",
      [
        ["Enter", "Edit cell (or just start typing)"],
        ["Mod+Alt+N", "Set NULL"],
        ["Mod+N", "Add row"],
        ["Mod+Backspace", "Delete / undelete rows"],
        ["Mod+Alt+Z", "Revert selected changes"],
        ["Mod+Enter", "Preview and submit changes"],
        ["Mod+C", "Copy as TSV"],
        ["Shift+Mod+C", "Copy as CSV, JSON, SQL, Markdown"],
        ["Mod+A", "Select all"],
        ["Mod+F", "Filter rows / WHERE"],
        ["Mod+R", "Reload table"],
      ],
    ],
    [
      "Explorer",
      [
        ["Enter", "Open table data / expand"],
        ["Right", "Expand"],
        ["Left", "Collapse"],
        ["Mod+R", "Refresh node"],
      ],
    ],
  ];

  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape" || e.key === "Enter") {
      e.preventDefault();
      app.modal = null;
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="scrim" {@attach modalFocus} onmousedown={() => (app.modal = null)} onkeydown={onKey}>
  <div class="sheet" style="width: min(760px, 94vw)" onmousedown={(e) => e.stopPropagation()}>
    <div class="sheet-head">Keyboard shortcuts</div>
    <div class="sheet-body cols">
      {#each groups as [title, items]}
        <section>
          <h4>{title}</h4>
          {#each items as [k, label]}
            <div class="line"><span>{label}</span><kbd>{keyLabel(k)}</kbd></div>
          {/each}
        </section>
      {/each}
    </div>
  </div>
</div>

<style>
  .sheet {
    outline: none;
  }
  .cols {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px 28px;
  }
  h4 {
    margin: 8px 0 6px;
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--text-faint);
  }
  .line {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 3px 0;
    gap: 16px;
  }
</style>
