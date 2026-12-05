// Small fuzzy matcher for the command palette: subsequence match with bonuses
// for word starts and consecutive characters.

export interface FuzzyMatch {
  score: number;
  /** Indices into the text of matched characters (for highlighting). */
  positions: number[];
}

function isBoundary(text: string, i: number): boolean {
  if (i === 0) return true;
  const prev = text[i - 1] as string;
  const cur = text[i] as string;
  return /[\s/_\-.:(]/.test(prev) || (prev === prev.toLowerCase() && cur !== cur.toLowerCase());
}

export function fuzzyMatch(query: string, text: string): FuzzyMatch | null {
  const q = query.trim().toLowerCase();
  if (!q) return { score: 0, positions: [] };
  const t = text.toLowerCase();
  const positions: number[] = [];
  let score = 0;
  let ti = 0;
  let prevMatch = -2;
  for (let qi = 0; qi < q.length; qi++) {
    const c = q[qi] as string;
    if (c === " ") continue;
    // Prefer a boundary match ahead if one exists before the next plain match.
    let found = -1;
    for (let k = ti; k < t.length; k++) {
      if (t[k] === c) {
        if (found < 0) found = k;
        if (isBoundary(text, k) && k !== found && prevMatch !== found - 1) {
          found = k;
          break;
        }
        if (isBoundary(text, k) || prevMatch === k - 1) break;
      }
    }
    if (found < 0) return null;
    let s = 1;
    if (found === prevMatch + 1) s += 4;
    if (isBoundary(text, found)) s += 6;
    if (found === 0) s += 3;
    score += s - Math.min(3, (found - ti) * 0.1);
    positions.push(found);
    prevMatch = found;
    ti = found + 1;
  }
  // Shorter texts win ties.
  score -= t.length * 0.02;
  return { score, positions };
}

/** Rank items by fuzzy score; items that do not match are dropped. */
export function fuzzyFilter<T>(query: string, items: readonly T[], key: (t: T) => string): { item: T; match: FuzzyMatch }[] {
  const out: { item: T; match: FuzzyMatch }[] = [];
  for (const item of items) {
    const m = fuzzyMatch(query, key(item));
    if (m) out.push({ item, match: m });
  }
  if (query.trim()) out.sort((a, b) => b.match.score - a.match.score);
  return out;
}
