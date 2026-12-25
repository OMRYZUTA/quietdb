<script lang="ts" module>
  export interface MenuItem {
    label?: string;
    shortcut?: string;
    action?: () => void;
    disabled?: boolean;
    separator?: boolean;
    danger?: boolean;
  }
</script>

<script lang="ts">
  import { onMount, tick, untrack } from "svelte";

  let { x, y, items, onClose }: { x: number; y: number; items: MenuItem[]; onClose: () => void } = $props();
  let el: HTMLDivElement;
  // Start on the first item so a keyboard-opened menu works with Enter.
  let active = $state(untrack(() => items.findIndex((i) => !i.separator && !i.disabled)));
  let pos = $state({ left: 0, top: 0 });

  onMount(async () => {
    pos = { left: x, top: y };
    await tick();
    const r = el.getBoundingClientRect();
    pos = {
      left: Math.max(4, Math.min(x, window.innerWidth - r.width - 6)),
      top: Math.max(4, Math.min(y, window.innerHeight - r.height - 6)),
    };
    el.focus();
  });

  function run(i: number) {
    const it = items[i];
    if (!it || it.separator || it.disabled) return;
    onClose();
    it.action?.();
  }

  function move(delta: number) {
    const n = items.length;
    let i = active;
    for (let k = 0; k < n; k++) {
      i = (i + delta + n) % n;
      if (!items[i].separator && !items[i].disabled) {
        active = i;
        return;
      }
    }
  }

  function onKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    } else if (e.key === "ArrowDown") {
      e.preventDefault();
      move(1);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      move(-1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      run(active);
    }
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="backdrop" onmousedown={onClose} oncontextmenu={(e) => { e.preventDefault(); onClose(); }}></div>
<div
  class="menu"
  role="menu"
  tabindex="-1"
  bind:this={el}
  style="left:{pos.left}px; top:{pos.top}px"
  onkeydown={onKey}
>
  {#each items as it, i}
    {#if it.separator}
      <div class="sep"></div>
    {:else}
      <div
        class="item"
        class:active={i === active}
        class:disabled={it.disabled}
        class:danger={it.danger}
        role="menuitem"
        tabindex="-1"
        aria-disabled={it.disabled}
        onmouseenter={() => (active = it.disabled ? -1 : i)}
        onclick={() => run(i)}
        onkeydown={() => {}}
      >
        <span>{it.label}</span>
        {#if it.shortcut}<span class="sc">{it.shortcut}</span>{/if}
      </div>
    {/if}
  {/each}
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 90;
  }
  .menu {
    position: fixed;
    z-index: 91;
    min-width: 200px;
    background: var(--bg-raised);
    border: 1px solid var(--border);
    border-radius: 8px;
    box-shadow: var(--shadow);
    padding: 4px;
    outline: none;
  }
  .item {
    display: flex;
    justify-content: space-between;
    gap: 24px;
    padding: 4px 10px;
    border-radius: 4px;
    line-height: 18px;
  }
  .item.active {
    background: var(--accent);
    color: var(--accent-text);
  }
  .item.active .sc {
    color: var(--accent-text);
  }
  .item.disabled {
    color: var(--text-faint);
  }
  .item.danger:not(.active) {
    color: var(--danger);
  }
  .sc {
    color: var(--text-faint);
    font-size: 12px;
  }
  .sep {
    height: 1px;
    background: var(--border);
    margin: 4px 6px;
  }
</style>
