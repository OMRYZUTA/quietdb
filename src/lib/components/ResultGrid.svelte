<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import { call, copyText, errorMessage } from "../ipc";
  import {
    autoWidths,
    cellValue,
    insertedIndex,
    insertedRef,
    isModified,
    measureText,
    preview,
    setCell,
    viewRows,
    type RowRef,
    type SortDir,
  } from "../grid";
  import { qualify, keyLabel } from "../sql";
  import { app, type GridEdits } from "../state.svelte";
  import type { Format, StatementResult, Value } from "../types";
  import ContextMenu, { type MenuItem } from "./ContextMenu.svelte";

  let {
    result,
    edits,
    connId,
    filter = "",
    sort = null,
    onSort,
    focusColumn = null,
    onFocusDone,
    onSubmit,
    onReload,
    onFind,
  }: {
    result: StatementResult;
    edits: GridEdits;
    connId: string;
    filter?: string;
    /** Server-side sort state; when `onSort` is set the grid does not sort rows itself. */
    sort?: { col: number; dir: SortDir } | null;
    onSort?: (s: { col: number; dir: SortDir } | null) => void;
    focusColumn?: string | null;
    onFocusDone?: () => void;
    onSubmit?: () => void;
    onReload?: () => void;
    onFind?: () => void;
  } = $props();

  const ROW_H = 24;
  const HEAD_H = 28;
  const NUM_W_MIN = 44;
  const MONO = '12.5px "SF Mono", SFMono-Regular, ui-monospace, Menlo, monospace';
  const UI = "12px -apple-system, BlinkMacSystemFont, sans-serif";

  let el: HTMLDivElement;
  let scrollTop = $state(0);
  let scrollLeft = $state(0);
  let viewW = $state(800);
  let viewH = $state(400);
  let widths = $state<number[]>([]);
  let localSort = $state<{ col: number; dir: SortDir } | null>(null);
  let anchor = $state({ r: 0, c: 0 });
  let cursor = $state({ r: 0, c: 0 });
  /** Whole-row selection (row header clicks). */
  let rowMode = $state(false);
  let editing = $state<{ r: number; c: number; text: string; isNull: boolean } | null>(null);
  let menu = $state<{ x: number; y: number; items: MenuItem[] } | null>(null);
  let editor = $state<HTMLTextAreaElement | null>(null);
  let lastCopyAt = 0;

  const editable = $derived(!!result.editTarget);
  const dialect = $derived(app.dialect(connId));
  const activeSort = $derived(onSort ? sort : localSort);

  // Reset layout when a new result arrives.
  $effect(() => {
    const r = result;
    untrack(() => {
      widths = autoWidths(r.columns, r.rows, MONO, UI, r.editTarget?.keyColumns);
      localSort = null;
      anchor = { r: 0, c: 0 };
      cursor = { r: 0, c: 0 };
      rowMode = false;
      editing = null;
      if (el) {
        el.scrollTop = 0;
        el.scrollLeft = 0;
      }
    });
  });

  const view = $derived(viewRows(result.rows, result.columns, filter, onSort ? null : localSort));
  const rows: RowRef[] = $derived([...view, ...edits.inserts.map((_, i) => insertedRef(i))]);
  const numW = $derived(Math.max(NUM_W_MIN, measureText(String(rows.length), UI) + 20));
  const offsets = $derived.by(() => {
    const o: number[] = [];
    let x = 0;
    for (const w of widths) {
      o.push(x);
      x += w;
    }
    o.push(x);
    return o;
  });
  const totalW = $derived(offsets[offsets.length - 1] ?? 0);

  const firstRow = $derived(Math.max(0, Math.floor(scrollTop / ROW_H) - 4));
  const lastRow = $derived(Math.min(rows.length, Math.ceil((scrollTop + viewH) / ROW_H) + 4));
  const visibleRows = $derived(Array.from({ length: Math.max(0, lastRow - firstRow) }, (_, i) => firstRow + i));
  const visibleCols = $derived.by(() => {
    const left = scrollLeft - numW;
    const right = scrollLeft + viewW;
    const out: number[] = [];
    for (let c = 0; c < widths.length; c++) {
      if (offsets[c + 1] >= left - 200 && offsets[c] <= right + 200) out.push(c);
    }
    return out;
  });

  const sel = $derived({
    r0: Math.min(anchor.r, cursor.r),
    r1: Math.max(anchor.r, cursor.r),
    c0: rowMode ? 0 : Math.min(anchor.c, cursor.c),
    c1: rowMode ? result.columns.length - 1 : Math.max(anchor.c, cursor.c),
  });

  const selectedRefs = $derived(rows.slice(sel.r0, sel.r1 + 1));

  onMount(() => {
    const ro = new ResizeObserver(() => {
      viewW = el.clientWidth;
      viewH = el.clientHeight - HEAD_H;
    });
    ro.observe(el);
    return () => ro.disconnect();
  });

  // Jump to a column requested by search everywhere.
  $effect(() => {
    const name = focusColumn;
    if (!name || widths.length === 0) return;
    const c = result.columns.findIndex((col) => col.name === name);
    untrack(() => {
      if (c >= 0) {
        rowMode = false;
        anchor = { r: 0, c };
        cursor = { r: 0, c };
        tick().then(() => {
          ensureVisible(0, c, true);
          el?.focus();
        });
      }
      onFocusDone?.();
    });
  });

  export function focus() {
    el?.focus();
  }

  function ensureVisible(r: number, c: number, center = false) {
    if (!el) return;
    const top = r * ROW_H;
    const bottom = top + ROW_H;
    if (top < el.scrollTop) el.scrollTop = top;
    else if (bottom > el.scrollTop + el.clientHeight - HEAD_H) el.scrollTop = bottom - (el.clientHeight - HEAD_H);
    const left = offsets[c];
    const right = offsets[c + 1];
    const avail = el.clientWidth - numW;
    if (center && (left < el.scrollLeft || right > el.scrollLeft + avail)) {
      el.scrollLeft = Math.max(0, left - avail / 3);
    } else if (left < el.scrollLeft) el.scrollLeft = left;
    else if (right > el.scrollLeft + avail) el.scrollLeft = right - avail;
  }

  function moveTo(r: number, c: number, extend: boolean) {
    r = Math.max(0, Math.min(rows.length - 1, r));
    c = Math.max(0, Math.min(result.columns.length - 1, c));
    cursor = { r, c };
    if (!extend) {
      anchor = { r, c };
      rowMode = false;
    }
    ensureVisible(r, c);
  }

  function canEdit(ref: RowRef, c: number): boolean {
    if (!editable || !result.editTarget) return false;
    if (result.editTarget.columnTargets[c] == null) return false;
    if (ref >= 0 && edits.deleted[ref]) return false;
    return true;
  }

  function editBlockedReason(): string {
    return result.notEditableReason ?? "This result is read-only";
  }

  // ------------------------------------------------------------------ editing

  async function startEdit(r: number, c: number, initial?: string) {
    const ref = rows[r];
    if (ref === undefined) return;
    if (!canEdit(ref, c)) {
      app.flash(
        editable ? `Column ${result.columns[c].name} cannot be edited (computed or binary)` : `Read-only: ${editBlockedReason()}`,
        true,
      );
      return;
    }
    const v = cellValue(result, edits, ref, c);
    editing = {
      r,
      c,
      text: initial ?? (v == null ? "" : v),
      isNull: initial === undefined && v == null,
    };
    await tick();
    if (editor) {
      editor.focus();
      if (initial === undefined) editor.select();
      else editor.setSelectionRange(editor.value.length, editor.value.length);
      autosize();
    }
  }

  function autosize() {
    if (!editor) return;
    editor.style.height = "0px";
    editor.style.height = Math.min(Math.max(editor.scrollHeight, ROW_H), ROW_H * 10) + "px";
  }

  function commitEdit(value?: Value) {
    if (!editing) return;
    const { r, c, text, isNull } = editing;
    const v: Value = value !== undefined ? value : isNull ? null : text;
    setCell(result, edits, rows[r], c, v);
    editing = null;
    el.focus();
  }

  function cancelEdit() {
    editing = null;
    el.focus();
  }

  function onEditorKey(e: KeyboardEvent) {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      cancelEdit();
    } else if (e.key === "Enter" && !e.shiftKey && !e.altKey) {
      e.preventDefault();
      const r = editing!.r;
      commitEdit();
      moveTo(r + 1, cursor.c, false);
    } else if (e.key === "Tab") {
      e.preventDefault();
      commitEdit();
      moveTo(cursor.r, cursor.c + (e.shiftKey ? -1 : 1), false);
    } else if (e.key.toLowerCase() === "n" && e.metaKey && e.altKey) {
      e.preventDefault();
      commitEdit(null);
    } else if (e.key === "Enter" && (e.shiftKey || e.altKey)) {
      // newline: let the textarea handle Shift+Enter; insert for Alt+Enter
      if (e.altKey) {
        e.preventDefault();
        const t = editor!;
        t.setRangeText("\n", t.selectionStart, t.selectionEnd, "end");
        editing!.text = t.value;
        editing!.isNull = false;
        autosize();
      }
    }
  }

  // ------------------------------------------------------------------ row operations

  function setNull() {
    let changed = 0;
    for (const ref of selectedRefs) {
      for (let c = sel.c0; c <= sel.c1; c++) {
        if (canEdit(ref, c)) {
          setCell(result, edits, ref, c, null);
          changed++;
        }
      }
    }
    if (changed === 0) app.flash(editable ? "Nothing editable selected" : `Read-only: ${editBlockedReason()}`, true);
  }

  export async function addRow() {
    if (!editable) {
      app.flash(`Cannot add rows: ${editBlockedReason()}`, true);
      return;
    }
    edits.inserts.push(result.columns.map(() => undefined));
    await tick();
    const r = rows.length - 1;
    const c = result.editTarget!.columnTargets.findIndex((t, i) => t != null && !result.editTarget!.keyColumns.includes(i));
    moveTo(r, Math.max(0, c), false);
    void startEdit(r, Math.max(0, c));
  }

  export function deleteRows() {
    if (!editable) {
      app.flash(`Cannot delete rows: ${editBlockedReason()}`, true);
      return;
    }
    const fetched = selectedRefs.filter((r) => r >= 0);
    const inserted = selectedRefs.filter((r) => r < 0).map(insertedIndex);
    const allDeleted = fetched.length > 0 && fetched.every((r) => edits.deleted[r]);
    for (const r of fetched) {
      if (allDeleted) delete edits.deleted[r];
      else edits.deleted[r] = true;
    }
    for (const i of inserted.sort((a, b) => b - a)) edits.inserts.splice(i, 1);
    if (inserted.length) moveTo(Math.min(cursor.r, rows.length - 1), cursor.c, false);
  }

  function revertSelection() {
    for (const ref of selectedRefs) {
      if (ref >= 0) {
        delete edits.deleted[ref];
        const u = edits.updates[ref];
        if (u) {
          for (let c = sel.c0; c <= sel.c1; c++) delete u[c];
          if (Object.keys(u).length === 0) delete edits.updates[ref];
        }
      }
    }
    const inserted = selectedRefs.filter((r) => r < 0).map(insertedIndex);
    for (const i of inserted.sort((a, b) => b - a)) edits.inserts.splice(i, 1);
  }

  // ------------------------------------------------------------------ copy

  async function copy(format: Format, header?: boolean) {
    const cols = Array.from({ length: sel.c1 - sel.c0 + 1 }, (_, i) => sel.c0 + i);
    const columns = cols.map((c) => result.columns[c]);
    const data = selectedRefs.map((ref) => cols.map((c) => cellValue(result, edits, ref, c) ?? null));
    const t = result.editTarget?.table ?? (result.columns[0]?.source ? { schema: result.columns[0].source.schema, table: result.columns[0].source.table } : null);
    try {
      const text = await call<string>("format_rows", {
        options: {
          format,
          header: header ?? (format === "csv" || format === "markdown"),
          table: t ? qualify(dialect, t.schema, t.table) : null,
          dialect,
        },
        columns,
        rows: data,
      });
      await copyText(text);
      const what = data.length === 1 && cols.length === 1 ? "1 value" : `${data.length} row${data.length === 1 ? "" : "s"}`;
      app.flash(`Copied ${what} as ${format.toUpperCase()}`);
    } catch (e) {
      app.flash(`Copy failed: ${errorMessage(e)}`, true);
    }
  }

  function copyMenuItems(): MenuItem[] {
    return [
      { label: "Copy", shortcut: keyLabel("Mod+C"), action: () => copy("tsv") },
      { label: "Copy with Header", action: () => copy("tsv", true) },
      { separator: true },
      { label: "Copy as CSV", action: () => copy("csv") },
      { label: "Copy as JSON", action: () => copy("json") },
      { label: "Copy as SQL INSERT", action: () => copy("sql") },
      { label: "Copy as Markdown", action: () => copy("markdown") },
    ];
  }

  function cellRect(r: number, c: number) {
    const box = el.getBoundingClientRect();
    return {
      x: box.left + numW + offsets[c] - el.scrollLeft,
      y: box.top + HEAD_H + r * ROW_H - el.scrollTop,
    };
  }

  function openMenu(x: number, y: number) {
    const items: MenuItem[] = [
      ...copyMenuItems(),
      { separator: true },
      { label: "Edit Cell", shortcut: "↩", action: () => startEdit(cursor.r, cursor.c), disabled: !editable },
      { label: "Set NULL", shortcut: keyLabel("Mod+Alt+N"), action: setNull, disabled: !editable },
      { label: "Add Row", shortcut: keyLabel("Mod+N"), action: addRow, disabled: !editable },
      { label: "Delete Row", shortcut: keyLabel("Mod+Backspace"), action: deleteRows, disabled: !editable, danger: true },
      { label: "Revert Selected", shortcut: keyLabel("Mod+Alt+Z"), action: revertSelection, disabled: !editable },
    ];
    menu = { x, y, items };
  }

  // ------------------------------------------------------------------ keyboard

  function onKey(e: KeyboardEvent) {
    if (editing) return;
    const mod = e.metaKey || e.ctrlKey;
    const pageRows = Math.max(1, Math.floor(viewH / ROW_H) - 1);
    const lastR = rows.length - 1;
    const lastC = result.columns.length - 1;
    const k = e.key;
    const handled = () => {
      e.preventDefault();
      e.stopPropagation();
    };
    if (rows.length === 0 && !["n", "N", "r", "R", "f", "F"].includes(k)) return;
    switch (true) {
      case k === "ArrowDown":
        handled();
        return moveTo(mod ? lastR : cursor.r + 1, cursor.c, e.shiftKey);
      case k === "ArrowUp":
        handled();
        return moveTo(mod ? 0 : cursor.r - 1, cursor.c, e.shiftKey);
      case k === "ArrowRight":
        handled();
        return moveTo(cursor.r, mod ? lastC : cursor.c + 1, e.shiftKey);
      case k === "ArrowLeft":
        handled();
        return moveTo(cursor.r, mod ? 0 : cursor.c - 1, e.shiftKey);
      case k === "PageDown":
        handled();
        return moveTo(cursor.r + pageRows, cursor.c, e.shiftKey);
      case k === "PageUp":
        handled();
        return moveTo(cursor.r - pageRows, cursor.c, e.shiftKey);
      case k === "Home":
        handled();
        return moveTo(mod ? 0 : cursor.r, 0, e.shiftKey);
      case k === "End":
        handled();
        return moveTo(mod ? lastR : cursor.r, lastC, e.shiftKey);
      case k === "Tab":
        handled();
        return moveTo(cursor.r, cursor.c + (e.shiftKey ? -1 : 1), false);
      case k === "Escape":
        handled();
        anchor = { ...cursor };
        rowMode = false;
        return;
      case mod && k.toLowerCase() === "a":
        handled();
        anchor = { r: 0, c: 0 };
        cursor = { r: lastR, c: lastC };
        return;
      case mod && e.shiftKey && k.toLowerCase() === "c": {
        handled();
        const p = cellRect(cursor.r, cursor.c);
        menu = { x: p.x + 8, y: p.y + ROW_H, items: copyMenuItems() };
        return;
      }
      case mod && !e.shiftKey && k.toLowerCase() === "c":
        handled();
        lastCopyAt = Date.now();
        return void copy("tsv");
      case mod && e.altKey && k.toLowerCase() === "n":
      case mod && e.altKey && k === "˜": // Option+N dead key on macOS
        handled();
        return setNull();
      case mod && e.altKey && (k.toLowerCase() === "z" || k === "Ω"):
        handled();
        return revertSelection();
      case mod && !e.altKey && k.toLowerCase() === "n":
        handled();
        return void addRow();
      case mod && (k === "Backspace" || k === "Delete"):
        handled();
        return deleteRows();
      case mod && k === "Enter":
        handled();
        return onSubmit?.();
      case mod && k.toLowerCase() === "r":
        handled();
        return onReload?.();
      case mod && k.toLowerCase() === "f":
        handled();
        return onFind?.();
      case k === "Enter" || k === "F2":
        handled();
        return void startEdit(cursor.r, cursor.c);
      case k === "ContextMenu": {
        handled();
        const p = cellRect(cursor.r, cursor.c);
        return openMenu(p.x + 8, p.y + ROW_H);
      }
      case !mod && !e.altKey && k.length === 1:
        if (canEdit(rows[cursor.r], cursor.c)) {
          handled();
          void startEdit(cursor.r, cursor.c, k);
        }
        return;
    }
  }

  function onCopyEvent(e: ClipboardEvent) {
    if (editing) return;
    e.preventDefault();
    if (Date.now() - lastCopyAt < 300) return;
    void copy("tsv");
  }

  // ------------------------------------------------------------------ mouse

  let dragging = false;

  function pointToCell(ev: MouseEvent): { r: number; c: number } | null {
    const box = el.getBoundingClientRect();
    const x = ev.clientX - box.left + el.scrollLeft - numW;
    const y = ev.clientY - box.top + el.scrollTop - HEAD_H;
    if (y < 0) return null;
    const r = Math.min(rows.length - 1, Math.max(0, Math.floor(y / ROW_H)));
    let c = 0;
    while (c < widths.length - 1 && offsets[c + 1] <= x) c++;
    return { r, c };
  }

  function onCellDown(ev: MouseEvent, r: number, c: number) {
    if (ev.button !== 0) return;
    if (editing) commitEdit();
    el.focus();
    ev.preventDefault();
    rowMode = false;
    cursor = { r, c };
    if (!ev.shiftKey) anchor = { r, c };
    dragging = true;
    const move = (m: MouseEvent) => {
      if (!dragging) return;
      const p = pointToCell(m);
      if (p) {
        cursor = p;
        ensureVisible(p.r, p.c);
      }
    };
    const up = () => {
      dragging = false;
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  }

  function onRowNumDown(ev: MouseEvent, r: number) {
    if (ev.button !== 0) return;
    el.focus();
    ev.preventDefault();
    if (!ev.shiftKey) anchor = { r, c: 0 };
    cursor = { r, c: cursor.c };
    rowMode = true;
  }

  function onContext(ev: MouseEvent, r: number, c: number) {
    ev.preventDefault();
    const inside = r >= sel.r0 && r <= sel.r1 && c >= sel.c0 && c <= sel.c1;
    if (!inside) {
      rowMode = false;
      anchor = { r, c };
      cursor = { r, c };
    }
    openMenu(ev.clientX, ev.clientY);
  }

  function onHeaderDown(ev: MouseEvent, c: number) {
    if (ev.button !== 0) return;
    el.focus();
    ev.preventDefault();
    rowMode = false;
    if (!ev.shiftKey) anchor = { r: 0, c };
    cursor = { r: Math.max(0, rows.length - 1), c };
  }

  function toggleSort(ev: MouseEvent, c: number) {
    ev.stopPropagation();
    ev.preventDefault();
    const cur = activeSort;
    const next: { col: number; dir: SortDir } | null =
      !cur || cur.col !== c ? { col: c, dir: "asc" } : cur.dir === "asc" ? { col: c, dir: "desc" } : null;
    if (onSort) onSort(next);
    else localSort = next;
  }

  function startResize(ev: MouseEvent, c: number) {
    ev.stopPropagation();
    ev.preventDefault();
    const startX = ev.clientX;
    const start = widths[c];
    const move = (m: MouseEvent) => {
      widths[c] = Math.max(40, start + m.clientX - startX);
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  }

  function autofit(ev: MouseEvent, c: number) {
    ev.stopPropagation();
    let w = measureText(result.columns[c].name, `600 ${UI}`) + measureText(result.columns[c].typeName, UI) + 40;
    for (const ref of rows) {
      const v = cellValue(result, edits, ref, c);
      w = Math.max(w, measureText(v == null ? "NULL" : preview(v).slice(0, 200), MONO) + 18);
    }
    widths[c] = Math.round(Math.min(w, 900));
  }

  function onScroll() {
    scrollTop = el.scrollTop;
    scrollLeft = el.scrollLeft;
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div
  class="grid"
  tabindex="0"
  role="grid"
  aria-rowcount={rows.length}
  bind:this={el}
  onscroll={onScroll}
  onkeydown={onKey}
  oncopy={onCopyEvent}
>
  <div class="content" style="width:{numW + totalW}px; height:{HEAD_H + rows.length * ROW_H}px">
    <div class="header" style="width:{numW + totalW}px">
      <div class="corner" style="width:{numW}px">
        {#if result.editTarget}<span class="pen" title="Editable: {result.editTarget.table.table}">✎</span>{/if}
      </div>
      {#each visibleCols as c (c)}
        {@const col = result.columns[c]}
        {@const s = activeSort && activeSort.col === c ? activeSort.dir : null}
        <!-- svelte-ignore a11y_interactive_supports_focus -->
        <div
          class="hcell"
          class:sel={c >= sel.c0 && c <= sel.c1}
          class:key={result.editTarget?.keyColumns.includes(c)}
          role="columnheader"
          style="left:{numW + offsets[c]}px; width:{widths[c]}px"
          title="{col.name} {col.typeName}{col.source ? `\n${col.source.schema}.${col.source.table}.${col.source.column}` : ''}"
          onmousedown={(e) => onHeaderDown(e, c)}
        >
          <span class="hname">{col.name}</span>
          <span class="htype">{col.typeName}</span>
          <button
            class="sortbtn"
            class:on={s}
            tabindex="-1"
            title="Sort"
            onmousedown={(e) => e.stopPropagation()}
            onclick={(e) => toggleSort(e, c)}>{s === "desc" ? "↓" : s === "asc" ? "↑" : "↕"}</button
          >
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div class="resize" onmousedown={(e) => startResize(e, c)} ondblclick={(e) => autofit(e, c)}></div>
        </div>
      {/each}
    </div>

    {#each visibleRows as r (r)}
      {@const ref = rows[r]}
      {@const inserted = ref < 0}
      {@const deleted = ref >= 0 && !!edits.deleted[ref]}
      {@const rowSel = r >= sel.r0 && r <= sel.r1}
      <div
        class="row"
        class:inserted
        class:deleted
        class:odd={r % 2 === 1}
        style="top:{HEAD_H + r * ROW_H}px; width:{numW + totalW}px"
      >
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div
          class="rownum"
          class:sel={rowSel}
          style="width:{numW}px"
          onmousedown={(e) => onRowNumDown(e, r)}
          oncontextmenu={(e) => onContext(e, r, cursor.c)}
        >
          {inserted ? "+" : r + 1}
        </div>
        {#each visibleCols as c (c)}
          {@const v = cellValue(result, edits, ref, c)}
          {@const kind = result.columns[c].kind}
          <!-- svelte-ignore a11y_no_static_element_interactions -->
          <div
            class="cell mono"
            class:num={kind === "number"}
            class:null={v === null}
            class:dflt={v === undefined}
            class:mod={isModified(edits, ref, c)}
            class:insel={rowSel && c >= sel.c0 && c <= sel.c1}
            class:cur={r === cursor.r && c === cursor.c}
            style="left:{numW + offsets[c]}px; width:{widths[c]}px"
            onmousedown={(e) => onCellDown(e, r, c)}
            ondblclick={() => startEdit(r, c)}
            oncontextmenu={(e) => onContext(e, r, c)}
          >
            {v === undefined ? "default" : v === null ? "NULL" : preview(v)}
          </div>
        {/each}
      </div>
    {/each}

    {#if editing}
      <textarea
        class="editor mono"
        bind:this={editor}
        style="left:{numW + offsets[editing.c]}px; top:{HEAD_H + editing.r * ROW_H}px; width:{Math.max(widths[editing.c], 180)}px"
        value={editing.text}
        placeholder={editing.isNull ? "NULL" : ""}
        spellcheck="false"
        autocomplete="off"
        oninput={(e) => {
          editing!.text = (e.target as HTMLTextAreaElement).value;
          editing!.isNull = false;
          autosize();
        }}
        onkeydown={onEditorKey}
        onblur={() => editing && commitEdit()}
      ></textarea>
    {/if}
  </div>

  {#if rows.length === 0}
    <div class="empty">{filter ? "No rows match the filter" : "No rows"}</div>
  {/if}
</div>

{#if menu}
  <ContextMenu x={menu.x} y={menu.y} items={menu.items} onClose={() => { menu = null; el.focus(); }} />
{/if}

<style>
  .grid {
    position: relative;
    overflow: auto;
    height: 100%;
    outline: none;
    background: var(--bg);
  }
  .content {
    position: relative;
  }
  .header {
    position: sticky;
    top: 0;
    height: 28px;
    z-index: 3;
    background: var(--bg-header);
    border-bottom: 1px solid var(--border);
  }
  .corner {
    position: sticky;
    left: 0;
    height: 28px;
    background: var(--bg-header);
    border-right: 1px solid var(--border);
    z-index: 4;
    display: flex;
    align-items: center;
    justify-content: center;
    color: var(--text-faint);
  }
  .pen {
    font-size: 12px;
  }
  .hcell {
    position: absolute;
    top: 0;
    height: 28px;
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 0 22px 0 8px;
    border-right: 1px solid var(--border);
    overflow: hidden;
    white-space: nowrap;
  }
  .hcell.sel {
    background: var(--sel);
  }
  .hname {
    font-weight: 600;
    font-size: 12px;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .hcell.key .hname::before {
    content: "🔑";
    font-size: 9px;
    margin-right: 4px;
    filter: grayscale(0.2);
  }
  .htype {
    color: var(--text-faint);
    font-size: 11px;
    overflow: hidden;
    text-overflow: ellipsis;
    flex: 1;
    min-width: 0;
  }
  .sortbtn {
    position: absolute;
    right: 5px;
    top: 5px;
    width: 16px;
    height: 18px;
    padding: 0;
    border: none;
    background: transparent;
    color: var(--text-faint);
    font-size: 11px;
    opacity: 0;
    border-radius: 3px;
  }
  .hcell:hover .sortbtn,
  .sortbtn.on {
    opacity: 1;
  }
  .sortbtn.on {
    color: var(--accent);
    font-weight: 700;
  }
  .resize {
    position: absolute;
    right: -3px;
    top: 0;
    width: 7px;
    height: 100%;
    cursor: col-resize;
    z-index: 2;
  }
  .row {
    position: absolute;
    left: 0;
    height: 24px;
  }
  .row.odd {
    background: color-mix(in srgb, var(--bg-hover) 45%, transparent);
  }
  .row.inserted {
    background: var(--new-bg);
  }
  .row.deleted {
    background: var(--del-bg);
  }
  .row.deleted .cell {
    text-decoration: line-through;
    color: var(--text-muted);
  }
  .rownum {
    position: sticky;
    left: 0;
    height: 24px;
    line-height: 24px;
    text-align: right;
    padding-right: 8px;
    color: var(--text-faint);
    font-size: 11px;
    background: var(--bg-header);
    border-right: 1px solid var(--border);
    z-index: 2;
    font-variant-numeric: tabular-nums;
  }
  .rownum.sel {
    background: color-mix(in srgb, var(--accent) 16%, var(--bg-header));
    color: var(--text);
  }
  .cell {
    position: absolute;
    top: 0;
    height: 24px;
    line-height: 23px;
    padding: 0 8px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    border-right: 1px solid color-mix(in srgb, var(--border) 60%, transparent);
    border-bottom: 1px solid color-mix(in srgb, var(--border) 60%, transparent);
  }
  .cell.num {
    text-align: right;
    color: var(--number);
  }
  .cell.null,
  .cell.dflt {
    color: var(--null);
    font-style: italic;
  }
  .cell.mod {
    background: var(--mod-bg);
  }
  .cell.insel {
    background: var(--sel);
  }
  .cell.mod.insel {
    background: color-mix(in srgb, var(--mod-bg) 50%, var(--sel-strong));
  }
  .cell.cur {
    box-shadow: inset 0 0 0 1.5px var(--accent);
  }
  .grid:not(:focus-within) .cell.cur {
    box-shadow: inset 0 0 0 1.5px color-mix(in srgb, var(--accent) 45%, transparent);
  }
  .editor {
    position: absolute;
    z-index: 5;
    min-height: 24px;
    padding: 3px 7px;
    border: 1.5px solid var(--accent);
    border-radius: 0;
    resize: none;
    line-height: 16px;
    background: var(--bg-input);
    box-shadow: 0 4px 16px rgba(0, 0, 0, 0.18);
    overflow: auto;
  }
  .empty {
    position: absolute;
    top: 60px;
    left: 0;
    right: 0;
    text-align: center;
    color: var(--text-faint);
    pointer-events: none;
  }
</style>
