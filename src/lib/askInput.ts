// Tells whether the text in the Ask box might be SQL rather than plain words.
// It only decides whether to try running it first; the database (and, when it
// fails, Claude) makes the final call, so words like "show me ..." that start
// with a SQL keyword still end up answered as questions.

const STARTERS = new Set([
  "select", "with", "show", "explain", "values", "table", "describe", "desc",
  "insert", "update", "delete", "create", "drop", "alter", "truncate", "merge", "set",
]);

/** Drops leading `-- line` and `/* block *​/` comments. */
function stripLeadingComments(text: string): string {
  let t = text.trimStart();
  for (;;) {
    if (t.startsWith("--")) {
      const nl = t.indexOf("\n");
      t = nl < 0 ? "" : t.slice(nl + 1).trimStart();
    } else if (t.startsWith("/*")) {
      const end = t.indexOf("*/");
      t = end < 0 ? "" : t.slice(end + 2).trimStart();
    } else return t;
  }
}

const TYPO_TARGETS = ["select", "insert", "update", "delete", "explain", "values"];

function editDistance(a: string, b: string): number {
  let prev = Array.from({ length: b.length + 1 }, (_, i) => i);
  for (let i = 1; i <= a.length; i++) {
    const row = [i];
    for (let j = 1; j <= b.length; j++) {
      row[j] = Math.min(prev[j] + 1, row[j - 1] + 1, prev[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
    }
    prev = row;
  }
  return prev[b.length];
}

export function looksLikeSql(text: string): boolean {
  const body = stripLeadingComments(text);
  const first = /^[A-Za-z_]+/.exec(body)?.[0].toLowerCase();
  if (!first) return false;
  if (STARTERS.has(first)) return true;
  // A misspelled keyword counts only with SQL structure after it ("selct * from t").
  const structured = /\b(from|where|into|set|join)\b|[*(]/i.test(body);
  return structured && TYPO_TARGETS.some((k) => editDistance(first, k) <= 2);
}

/** Core error kind for a statement the Ask tab refuses because it would write. */
export const READ_ONLY_KIND = "read_only";
