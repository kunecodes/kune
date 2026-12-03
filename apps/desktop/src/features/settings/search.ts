export function matchesQuery(query: string, fields: (string | null | undefined)[]): boolean {
    const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
    if (terms.length === 0) return true;
    const haystack = fields.filter(Boolean).join(" ").toLowerCase();
    return terms.every((term) => haystack.includes(term));
}
