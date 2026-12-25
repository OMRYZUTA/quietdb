import { describe, expect, it } from "vitest";
import { defaultDatabase, defaultSchema } from "./tree";

describe("defaultDatabase", () => {
  it("prefers the configured database", () => {
    expect(defaultDatabase(["postgres", "shop", "billing"], "shop")).toBe("shop");
  });

  it("falls back to the only database", () => {
    expect(defaultDatabase(["shop_db"], "")).toBe("shop_db");
    expect(defaultDatabase(["shop"], "missing")).toBe("shop");
  });

  it("opens nothing when several databases and none configured", () => {
    expect(defaultDatabase(["postgres", "shop"], "")).toBeNull();
    expect(defaultDatabase(["postgres", "shop"], "missing")).toBeNull();
    expect(defaultDatabase([], "")).toBeNull();
  });
});

describe("defaultSchema", () => {
  it("opens public on PostgreSQL and CockroachDB", () => {
    expect(defaultSchema(["billing", "public"], "postgres", "shop")).toBe("public");
    expect(defaultSchema(["crdb_internal", "public"], "cockroach", "")).toBe("public");
  });

  it("falls back to the only schema", () => {
    expect(defaultSchema(["app"], "postgres", "")).toBe("app");
  });

  it("opens nothing when several schemas and no public", () => {
    expect(defaultSchema(["app", "billing"], "postgres", "")).toBeNull();
  });

  it("opens the configured database on MySQL", () => {
    expect(defaultSchema(["shop", "sys", "billing"], "mysql", "shop")).toBe("shop");
    expect(defaultSchema(["shop_db"], "mysql", "")).toBe("shop_db");
    expect(defaultSchema(["public", "shop"], "mysql", "")).toBeNull();
  });
});
