// Fuzzy matching for search everywhere: a subsequence match scored like an
// IDE "go to" box. Word starts (after _ . or a case change) and consecutive
// runs score high; gaps cost a little.

export interface Match {
  score: number;
  /** Indexes of matched characters in the candidate. */
  positions: number[];
}

function isWordStart(s: string, i: number): boolean {
  if (i === 0) return true;
  const prev = s[i - 1];
  const cur = s[i];
  if (prev === "_" || prev === "." || prev === " " || prev === "-") return true;
  return prev === prev.toLowerCase() && cur !== cur.toLowerCase();
}

/**
 * Best-scoring subsequence alignment, O(query x candidate). Each matched
 * character scores 1, +8 on a word start, +6 when it directly follows the
 * previous match, +6 when the whole match starts the candidate.
 */
export function fuzzyMatch(query: string, candidate: string): Match | null {
  const q = query.toLowerCase().replace(/\s+/g, "");
  if (!q) return { score: 0, positions: [] };
  const c = candidate.toLowerCase();
  const n = q.length;
  const m = c.length;
  if (n > m) return null;
  const NEG = -1e9;
  // score[i][j]: best score with q[i] matched at c[j]; from[i][j]: where q[i-1] matched.
  const score: Float64Array[] = [];
  const from: Int32Array[] = [];
  for (let i = 0; i < n; i++) {
    const row = new Float64Array(m).fill(NEG);
    const back = new Int32Array(m).fill(-1);
    // running best of score[i-1][k] for k <= j-2
    let bestPrev = NEG;
    let bestPrevAt = -1;
    for (let j = i; j < m; j++) {
      if (i > 0 && j >= 2 && score[i - 1][j - 2] > bestPrev) {
        bestPrev = score[i - 1][j - 2];
        bestPrevAt = j - 2;
      }
      if (c[j] !== q[i]) continue;
      const base = 1 + (isWordStart(candidate, j) ? 8 : 0);
      if (i === 0) {
        row[j] = base + (j === 0 ? 6 : 0);
        continue;
      }
      const consec = j >= 1 ? score[i - 1][j - 1] + 6 : NEG;
      if (consec >= bestPrev && consec > NEG / 2) {
        row[j] = base + consec;
        back[j] = j - 1;
      } else if (bestPrev > NEG / 2) {
        row[j] = base + bestPrev;
        back[j] = bestPrevAt;
      }
    }
    score.push(row);
    from.push(back);
  }
  let end = -1;
  let best = NEG;
  for (let j = 0; j < m; j++) {
    if (score[n - 1][j] > best) {
      best = score[n - 1][j];
      end = j;
    }
  }
  if (end < 0 || best < NEG / 2) return null;
  const positions = new Array<number>(n);
  for (let i = n - 1, j = end; i >= 0; i--) {
    positions[i] = j;
    j = from[i][j];
  }
  let total = best;
  if (c === q) total += 50;
  else if (c.startsWith(q)) total += 20;
  // shorter candidates win ties
  total -= candidate.length * 0.05;
  return { score: total, positions };
}

export interface SearchItem {
  kind: "table" | "view" | "column";
  schema: string;
  table: string;
  column?: string;
  typeName?: string;
  /** What the query is matched against. */
  text: string;
}

export interface SearchHit extends SearchItem {
  score: number;
  positions: number[];
}

/**
 * Ranks items against the query. A query containing "." matches against
 * `table.column` / `schema.table`; otherwise the bare name is matched, so
 * typing a column name finds it in every table.
 */
export function search(items: SearchItem[], query: string, limit = 200): SearchHit[] {
  const q = query.trim();
  if (!q) return [];
  const qualified = q.includes(".");
  const hits: SearchHit[] = [];
  for (const it of items) {
    const name = it.kind === "column" ? it.column! : it.table;
    const target = qualified ? it.text : name;
    const m = fuzzyMatch(q, target);
    if (!m) continue;
    const offset = qualified ? 0 : it.text.length - name.length;
    // tables first on equal footing: they are what people jump to most
    const bias = it.kind === "column" ? 0 : 2;
    hits.push({ ...it, score: m.score + bias, positions: m.positions.map((p) => p + offset) });
  }
  hits.sort((a, b) => b.score - a.score || a.text.localeCompare(b.text));
  return hits.slice(0, limit);
}
