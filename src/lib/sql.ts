import type { Dialect } from "./types";

export function quoteIdent(d: Dialect, ident: string): string {
  return d === "mysql" ? "`" + ident.replace(/`/g, "``") + "`" : '"' + ident.replace(/"/g, '""') + '"';
}

export function qualify(d: Dialect, schema: string, table: string): string {
  return schema ? `${quoteIdent(d, schema)}.${quoteIdent(d, table)}` : quoteIdent(d, table);
}

/** Identifier as a user would type it: bare when safe, quoted otherwise. */
export function friendlyIdent(d: Dialect, ident: string): string {
  return /^[a-z_][a-z0-9_]*$/.test(ident) ? ident : quoteIdent(d, ident);
}

export const isMac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

/** Shortcut label in the platform's style, e.g. "Mod+Shift+C" -> "⇧⌘C". */
export function keyLabel(combo: string): string {
  if (!isMac) return combo.replace("Mod", "Ctrl");
  const parts = combo.split("+");
  const key = parts.pop()!;
  const mods = parts
    .map((p) => ({ Ctrl: "⌃", Alt: "⌥", Shift: "⇧", Mod: "⌘" })[p] ?? p)
    .sort((a, b) => "⌃⌥⇧⌘".indexOf(a) - "⌃⌥⇧⌘".indexOf(b))
    .join("");
  const k = { Enter: "↩", Backspace: "⌫", Up: "↑", Down: "↓", Left: "←", Right: "→", Escape: "Esc", Tab: "⇥" }[key] ?? key;
  return mods + k;
}

/** Compact type names as people write them (varchar(20), timestamptz). */
export function shortType(t: string): string {
  return t
    .replace(/^character varying/, "varchar")
    .replace(/^timestamp\((\d+)\) with time zone$/, "timestamptz($1)")
    .replace(/^timestamp with time zone$/, "timestamptz")
    .replace(/^timestamp\((\d+)\) without time zone$/, "timestamp($1)")
    .replace(/^timestamp without time zone$/, "timestamp")
    .replace(/^time with time zone$/, "timetz")
    .replace(/^time without time zone$/, "time")
    .replace(/^character\b/, "char")
    .replace(/^double precision$/, "float8")
    .replace(/^bit varying/, "varbit");
}
