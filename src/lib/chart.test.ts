import { describe, expect, it } from "vitest";
import { niceTicks, resolveChart } from "./chart";
import type { ColumnMeta, StatementResult, ValueKind } from "./types";

// Intent: the AI's chart suggestion is checked against the aggregation's real
// columns, and falls back to a table when it cannot be drawn (plan LEAN-3).
function result(cols: [string, ValueKind][], rows: (string | null)[][]): StatementResult {
  const columns: ColumnMeta[] = cols.map(([name, kind]) => ({ name, kind, typeName: kind }));
  return { sql: "", columns, rows, truncated: false, affected: null, elapsedMs: 1, rerunnable: true };
}

const byPlatform = result(
  [["platform", "text"], ["shops", "number"]],
  [["shopify", "42"], ["magento", "17"], ["custom", "11"]],
);

describe("resolveChart", () => {
  it("draws a valid bar suggestion as asked", () => {
    const c = resolveChart({ type: "bar", x: "platform", y: ["shops"], title: "t" }, byPlatform);
    expect(c.kind).toBe("bar");
    expect(c.note).toBeNull();
    expect(c.labels).toEqual(["shopify", "magento", "custom"]);
    expect(c.series).toEqual([{ name: "shops", values: [42, 17, 11] }]);
  });

  it("matches column names ignoring case", () => {
    const c = resolveChart({ type: "line", x: "PLATFORM", y: ["Shops"], title: "" }, byPlatform);
    expect(c.kind).toBe("line");
    expect(c.note).toBeNull();
  });

  it("repairs a column the result does not have", () => {
    const c = resolveChart({ type: "bar", x: "platform", y: ["total"], title: "" }, byPlatform);
    expect(c.kind).toBe("bar");
    expect(c.series.map((s) => s.name)).toEqual(["shops"]);
    expect(c.note).toMatch(/plotted the numeric columns/);
  });

  it("falls back to a table when y is not numeric", () => {
    const r = result([["platform", "text"], ["status", "text"]], [["shopify", "live"]]);
    const c = resolveChart({ type: "bar", x: "platform", y: ["status"], title: "" }, r);
    expect(c.kind).toBe("table");
    expect(c.note).toMatch(/No numeric column/);
  });

  it("falls back to a table with a note when there are no rows", () => {
    const r = result([["platform", "text"], ["shops", "number"]], []);
    expect(resolveChart({ type: "bar", x: "platform", y: ["shops"], title: "" }, r).note).toMatch(/no rows/);
  });

  it("shows a number chart from the first row", () => {
    const r = result([["live_shops", "number"]], [["1234"]]);
    const c = resolveChart({ type: "number", x: "", y: ["live_shops"], title: "" }, r);
    expect(c).toMatchObject({ kind: "number", value: "1234", valueLabel: "live_shops", note: null });
  });

  it("honours the type the person picked over the suggestion", () => {
    expect(resolveChart({ type: "bar", x: "platform", y: ["shops"], title: "" }, byPlatform, "table").kind).toBe("table");
    expect(resolveChart({ type: "table", x: "", y: [], title: "" }, byPlatform, "line").kind).toBe("line");
  });

  it("keeps at most 4 series and 50 points", () => {
    const cols: [string, ValueKind][] = [["d", "text"], ...[1, 2, 3, 4, 5].map((i) => [`m${i}`, "number"] as [string, ValueKind])];
    const rows = Array.from({ length: 60 }, (_, i) => [`d${i}`, "1", "2", "3", "4", "5"]);
    const c = resolveChart({ type: "line", x: "d", y: ["m1", "m2", "m3", "m4", "m5"], title: "" }, result(cols, rows));
    expect(c.series).toHaveLength(4);
    expect(c.labels).toHaveLength(50);
    expect(c.truncated).toBe(true);
  });
});

describe("niceTicks", () => {
  it("rounds the axis to readable steps", () => {
    expect(niceTicks(42)).toEqual([0, 20, 40, 60]);
    expect(niceTicks(0)).toEqual([0, 1]);
  });
});
