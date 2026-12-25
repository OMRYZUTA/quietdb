// Pure helpers for result grids: turning pending edits into RowEdits, sorting
// and filtering views, and measuring column widths.

import type { GridEdits } from "./state.svelte";
import type { ColumnMeta, Row, RowEdit, StatementResult, Value } from "./types";

/** Display rows reference either a fetched row (>= 0) or an inserted row (< 0, -(i+1)). */
export type RowRef = number;

export function insertedRef(i: number): RowRef {
  return -(i + 1);
}

export function insertedIndex(ref: RowRef): number {
  return -ref - 1;
}

export function cellValue(result: StatementResult, edits: GridEdits, ref: RowRef, col: number): Value | undefined {
  if (ref < 0) return edits.inserts[insertedIndex(ref)]?.[col];
  const u = edits.updates[ref];
  if (u && col in u) return u[col];
  return result.rows[ref]?.[col] ?? null;
}

export function isModified(edits: GridEdits, ref: RowRef, col: number): boolean {
  return ref >= 0 && !!edits.updates[ref] && col in edits.updates[ref];
}

/** Records a cell change; setting a cell back to its original value drops the change. */
export function setCell(result: StatementResult, edits: GridEdits, ref: RowRef, col: number, value: Value) {
  if (ref < 0) {
    edits.inserts[insertedIndex(ref)][col] = value;
    return;
  }
  const original = result.rows[ref][col];
  const row = edits.updates[ref] ?? {};
  if (original === value) {
    delete row[col];
  } else {
    row[col] = value;
  }
  if (Object.keys(row).length === 0) delete edits.updates[ref];
  else edits.updates[ref] = row;
}

export function toRowEdits(result: StatementResult, edits: GridEdits): RowEdit[] {
  const out: RowEdit[] = [];
  for (const key of Object.keys(edits.deleted)) {
    out.push({ kind: "delete", original: result.rows[Number(key)] });
  }
  for (const [key, cols] of Object.entries(edits.updates)) {
    const ri = Number(key);
    if (edits.deleted[ri]) continue;
    out.push({
      kind: "update",
      original: result.rows[ri],
      changes: Object.entries(cols).map(([c, value]) => ({ column: Number(c), value })),
    });
  }
  for (const row of edits.inserts) {
    out.push({
      kind: "insert",
      values: row.flatMap((value, column) => (value === undefined ? [] : [{ column, value }])),
    });
  }
  return out;
}

/** Applies submitted edits to the fetched rows (used when a result cannot be re-run). */
export function applyLocally(result: StatementResult, edits: GridEdits): Row[] {
  const rows: Row[] = [];
  result.rows.forEach((r, i) => {
    if (edits.deleted[i]) return;
    const u = edits.updates[i];
    rows.push(u ? r.map((v, c) => (c in u ? u[c] : v)) : r);
  });
  for (const ins of edits.inserts) rows.push(ins.map((v) => (v === undefined ? null : v)));
  return rows;
}

export type SortDir = "asc" | "desc";

function compare(a: Value, b: Value, numeric: boolean): number {
  if (a === b) return 0;
  if (a === null) return 1; // NULLs last
  if (b === null) return -1;
  if (numeric) {
    const x = Number(a);
    const y = Number(b);
    if (!Number.isNaN(x) && !Number.isNaN(y)) return x - y;
  }
  return a.localeCompare(b, undefined, { numeric: true, sensitivity: "base" });
}

/** Indexes of fetched rows in display order, after client-side filter and sort. */
export function viewRows(
  rows: Row[],
  columns: ColumnMeta[],
  filter: string,
  sort: { col: number; dir: SortDir } | null,
): number[] {
  let idx = rows.map((_, i) => i);
  const f = filter.trim().toLowerCase();
  if (f) idx = idx.filter((i) => rows[i].some((v) => v !== null && v.toLowerCase().includes(f)));
  if (sort) {
    const numeric = columns[sort.col]?.kind === "number";
    const dir = sort.dir === "asc" ? 1 : -1;
    idx.sort((a, b) => compare(rows[a][sort.col], rows[b][sort.col], numeric) * dir || a - b);
  }
  return idx;
}

let canvas: HTMLCanvasElement | null = null;

export function measureText(text: string, font: string): number {
  canvas ??= document.createElement("canvas");
  const ctx = canvas.getContext("2d")!;
  ctx.font = font;
  return ctx.measureText(text).width;
}

/** Initial column widths from the header and a sample of values. */
export function autoWidths(columns: ColumnMeta[], rows: Row[], monoFont: string, uiFont: string, keyColumns: number[] = []): number[] {
  const sample = rows.slice(0, 200);
  return columns.map((c, ci) => {
    // name + gap + type (11px) + padding and the sort button
    let w = measureText(c.name, `600 ${uiFont}`) + measureText(c.typeName, uiFont) * 0.92 + 44 + (keyColumns.includes(ci) ? 14 : 0);
    for (const r of sample) {
      const v = r[ci];
      const s = v === null ? "NULL" : v.length > 80 ? v.slice(0, 80) : v;
      w = Math.max(w, measureText(s, monoFont) + 18);
    }
    return Math.round(Math.min(Math.max(w, 56), 380));
  });
}

/** Single-line preview of a value for a grid cell. */
export function preview(v: string): string {
  const s = v.length > 500 ? v.slice(0, 500) : v;
  return s.replace(/\r?\n/g, " ⏎ ").replace(/\t/g, " ");
}
