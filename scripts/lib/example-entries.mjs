const ENTRY = /\(\s*"([a-z][a-z0-9_]+)"\s*,\s*(?:\/\/[^\n]*\n\s*)*r#+"([\s\S]*?)"#+,?\s*\)/g;

export function parseExampleEntries(source) {
  return [...source.matchAll(ENTRY)].map((m) => ({ name: m[1], payload: m[2] }));
}

export function countByName(entries) {
  const counts = new Map();
  for (const { name } of entries) counts.set(name, (counts.get(name) ?? 0) + 1);
  return counts;
}
