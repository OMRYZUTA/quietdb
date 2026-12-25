// Turns the AI's chart suggestion into something drawable, checked against the
// aggregation's real columns: the model can name a column that does not exist
// or ask for a bar chart of text.

import type { ChartKind, ChartSuggestion, StatementResult } from "./types";

export interface Series {
  name: string;
  values: (number | null)[];
}

export interface ResolvedChart {
  kind: ChartKind;
  title: string;
  /** Why the suggestion was changed, or why only a table is possible. */
  note: string | null;
  labels: string[];
  series: Series[];
  /** The single value of a number chart. */
  value: string | null;
  valueLabel: string;
  truncated: boolean;
}

export const MAX_POINTS = 50;
export const MAX_SERIES = 4;

function colIndex(r: StatementResult, name: string): number {
  const exact = r.columns.findIndex((c) => c.name === name);
  return exact >= 0 ? exact : r.columns.findIndex((c) => c.name.toLowerCase() === name.trim().toLowerCase());
}

export function toNumber(v: string | null): number | null {
  if (v === null || v.trim() === "") return null;
  const n = Number(v);
  return Number.isFinite(n) ? n : null;
}

function asTable(title: string, note: string | null): ResolvedChart {
  return { kind: "table", title, note, labels: [], series: [], value: null, valueLabel: "", truncated: false };
}

/** `override` is the type the person picked in the chart's switch; it replaces the AI's type. */
export function resolveChart(s: ChartSuggestion, r: StatementResult, override?: ChartKind | null): ResolvedChart {
  const kind = override ?? s.type;
  const title = s.title;
  if (r.rows.length === 0) return asTable(title, "The aggregation returned no rows.");
  if (kind === "table") return asTable(title, null);

  const numeric = r.columns.map((c, i) => (c.kind === "number" ? i : -1)).filter((i) => i >= 0);
  const wanted = s.y.map((n) => colIndex(r, n));
  let notes: string[] = [];

  if (kind === "number") {
    const col = wanted.find((i) => numeric.includes(i)) ?? numeric[0];
    if (col === undefined) return asTable(title, "No numeric column to show as a number.");
    if (!wanted.includes(col)) notes.push(`column ${s.y[0] ?? ""} is not numeric or not in the result`);
    return {
      kind,
      title,
      note: notes.length ? `Used ${r.columns[col].name}: ${notes.join("; ")}.` : null,
      labels: [],
      series: [],
      value: r.rows[0][col],
      valueLabel: r.columns[col].name,
      truncated: false,
    };
  }

  // bar and line
  let x = colIndex(r, s.x);
  if (x < 0) {
    x = r.columns.findIndex((c) => c.kind !== "number");
    if (x < 0) x = 0;
    notes.push(`x column ${s.x ? `"${s.x}" ` : ""}is not in the result, used ${r.columns[x].name}`);
  }
  let ys = [...new Set(wanted.filter((i) => numeric.includes(i) && i !== x))];
  if (ys.length < s.y.length && ys.length > 0) notes.push("dropped y columns that are missing or not numeric");
  if (ys.length === 0) {
    ys = numeric.filter((i) => i !== x);
    if (ys.length === 0) return asTable(title, "No numeric column to plot, so the result is shown as a table.");
    notes.push("y columns were missing or not numeric, plotted the numeric columns");
  }
  ys = ys.slice(0, MAX_SERIES);
  const rows = r.rows.slice(0, MAX_POINTS);
  return {
    kind,
    title,
    note: notes.length ? `Chart adjusted: ${notes.join("; ")}.` : null,
    labels: rows.map((row) => row[x] ?? "null"),
    series: ys.map((i) => ({ name: r.columns[i].name, values: rows.map((row) => toNumber(row[i])) })),
    value: null,
    valueLabel: "",
    truncated: r.rows.length > MAX_POINTS,
  };
}

/** "Nice" axis maximum and ticks for values from 0 up. */
export function niceTicks(max: number, count = 4): number[] {
  if (!(max > 0)) return [0, 1];
  const raw = max / count;
  const pow = 10 ** Math.floor(Math.log10(raw));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * pow).find((s) => s >= raw) ?? 10 * pow;
  const ticks: number[] = [];
  for (let v = 0; v < max + step * 0.999; v += step) ticks.push(Number(v.toPrecision(12)));
  return ticks;
}

export function formatNumber(n: number): string {
  const abs = Math.abs(n);
  if (abs >= 1e9) return `${+(n / 1e9).toPrecision(3)}B`;
  if (abs >= 1e6) return `${+(n / 1e6).toPrecision(3)}M`;
  if (abs >= 1e4) return `${+(n / 1e3).toPrecision(3)}k`;
  return Number.isInteger(n) ? String(n) : String(+n.toPrecision(4));
}
