import { describe, expect, it } from "vitest";
import { looksLikeSql } from "./askInput";

// Captain's ask: the Ask pane tells SQL from plain words.
describe("looksLikeSql", () => {
  it("accepts statements, including after comments and in any case", () => {
    expect(looksLikeSql("SELECT status, count(*) FROM shop.orders GROUP BY status")).toBe(true);
    expect(looksLikeSql("  -- orders\n/* by status */ with t as (select 1) select * from t")).toBe(true);
    expect(looksLikeSql("selec * from shop.orders")).toBe(true);
    expect(looksLikeSql("selct status, count(*) frm shop.orders group by status")).toBe(true);
  });
  it("leaves plain words alone", () => {
    expect(looksLikeSql("how many partner accounts with more then 10 shops we have?")).toBe(false);
    expect(looksLikeSql("which shops went live last month, by platform?")).toBe(false);
    expect(looksLikeSql("selected shops last month")).toBe(false);
    expect(looksLikeSql("")).toBe(false);
    expect(looksLikeSql("-- only a comment")).toBe(false);
  });
});
