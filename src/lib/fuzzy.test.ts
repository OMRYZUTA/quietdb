import { describe, expect, it } from "vitest";
import { fuzzyMatch, search, type SearchItem } from "./fuzzy";

const items: SearchItem[] = [
  { kind: "table", schema: "public", table: "orders", text: "public.orders" },
  { kind: "table", schema: "public", table: "order_items", text: "public.order_items" },
  { kind: "column", schema: "public", table: "orders", column: "customer_id", text: "orders.customer_id" },
  { kind: "column", schema: "public", table: "customers", column: "id", text: "customers.id" },
  { kind: "table", schema: "billing", table: "customers", text: "billing.customers" },
];

describe("fuzzyMatch", () => {
  it("matches subsequences and rejects non-matches", () => {
    expect(fuzzyMatch("oi", "order_items")).not.toBeNull();
    expect(fuzzyMatch("xyz", "order_items")).toBeNull();
  });

  it("prefers word starts", () => {
    const m = fuzzyMatch("oi", "order_items")!;
    expect(m.positions).toEqual([0, 6]);
  });

  it("ranks exact and prefix matches higher", () => {
    expect(fuzzyMatch("orders", "orders")!.score).toBeGreaterThan(fuzzyMatch("orders", "order_items_stores")?.score ?? -1);
  });
});

describe("search", () => {
  it("finds tables and columns by bare name", () => {
    const hits = search(items, "cust");
    expect(hits.map((h) => h.text)).toContain("orders.customer_id");
    expect(hits.map((h) => h.text)).toContain("billing.customers");
  });

  it("matches qualified names when the query has a dot", () => {
    const hits = search(items, "orders.cid");
    expect(hits[0].text).toBe("orders.customer_id");
  });

  it("puts the exact table first", () => {
    expect(search(items, "orders")[0].text).toBe("public.orders");
  });

  it("highlights positions within the displayed text", () => {
    const hit = search(items, "cid").find((h) => h.column === "customer_id")!;
    expect(hit.positions.map((p) => hit.text[p]).join("")).toBe("cid");
  });
});
