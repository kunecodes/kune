// What `load_language` highlights. A pattern is only compiled once something gets to it, so each
// has the constructs that code in it usually has.
pub(crate) const SAMPLES: &[(&str, &str)] = &[
    (
        "json",
        r#"{ "name": "a\n", "on": true, "none": null, "list": [1, -2.5e3, { "b": [] }] }
"#,
    ),
    (
        "bash",
        r#"#!/usr/bin/env bash
# comment
set -euo pipefail
export NAME="${1:-default}" DIR=$(pwd)
if [ -f "$NAME" ] && [[ $DIR == *x* ]]; then
  echo 'one' | grep -E "two" > out.txt 2>&1 || exit 1
fi
for f in *.rs; do cargo test --workspace -p "$f"; done
run() { local n=$((1 + 2)); cat <<EOF
text $n
EOF
}
"#,
    ),
    (
        "rust",
        r##"//! doc
use std::{collections::HashMap, fmt};
/// doc
#[derive(Clone, Debug)]
pub(crate) struct Item<'a, T: Default> { pub name: &'a str, value: Option<T> }
enum Kind { One(u32), Two { x: f32 } }
const MAX: usize = 1_000;
impl<'a, T> fmt::Display for Item<'a, T> where T: Default + 'static {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { write!(f, "{} {:?}\n", self.name, 1.5) }
}
async fn run(input: &[u8]) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut map: HashMap<char, i64> = HashMap::new(); // comment
    /* block */
    if let Some(x) = input.first() && *x != b'\n' { map.insert('a', *x as i64); }
    for i in 0..=10 { match i { 0 | 1 => continue, n if n > 5 => break, _ => {} } }
    let all = input.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>();
    let raw = r#"raw"#;
    unsafe { std::ptr::null::<u8>() };
    Ok(all)?
}
mod tests { macro_rules! m { ($x:expr) => { $x }; } }
"##,
    ),
    (
        "ts",
        r#"import { readFile, type Stats } from "node:fs/promises";
// comment
/** doc */
export interface Props<T extends object = {}> { readonly name: string; items?: T[]; run(x: number): void }
type Kind = "a" | "b" | keyof Props<{}>;
enum Color { Red = 1 }
@decorate()
export abstract class Store<T> extends Base implements Props<T> {
  private static count = 0;
  constructor(private readonly url: string) { super(); }
  async load(id?: number): Promise<T | undefined> {
    const { a, ...rest } = await fetch(`${this.url}/x?id=${id ?? 1}`).then((r) => r.json());
    if (typeof a !== "string" || !/^x+$/gi.test(a)) throw new Error('no\n');
    for (const [key, value] of Object.entries(rest)) console.log(key, value as unknown);
    return a ? { ...rest, b: [1, 2.5, null] } : undefined;
  }
}
let last = Date.now(), timer: ReturnType<typeof setTimeout> | undefined;
var old = new Map<string, number>([["a", Math.max(1, 2)]]);
const list = (rows: Row[], on: boolean) => rows.filter((row) => row.id !== on && !row.gone)?.[0]!;
const row = await sql`select * from t where id = ${last}`.catch((error) => { log(error); });
const make = async function* ({ a = 1 }: { a?: number }, ...rest: any[]) { yield a as const; };
while (last-- > 0) { if (process.env.X instanceof Object) continue; else delete old["a"]; }
try { JSON.parse(`x`); } catch (error) { console.error(error); } finally { clearTimeout(timer); }
export default function main(): void { switch (1) { case 1: break; default: } }
"#,
    ),
    (
        "tsx",
        r#"import { useState } from "react";
export function App({ title }: { title: string }) {
  const [open, setOpen] = useState<boolean>(false);
  // comment
  return (
    <div className="app" onClick={() => setOpen(!open)}>
      {open && <Title text={`${title}!`} {...{}} />} text &amp; more
      {[1, 2].map((n) => <li key={n}>{n}</li>)}
    </div>
  );
}
"#,
    ),
    (
        "cs",
        r#"using System.Collections.Generic;
namespace App.Core;
/// <summary>doc</summary>
[Serializable]
public sealed class Item<T> : Base, IItem where T : class, new()
{
    private const int Max = 0x10;
    [SerializeField] private float speed = 1.5f;
    public string Name { get; private set; } = "a\n";
    public event Action<int>? Changed;
    public Item(string name) : base(name) => Name = name;
    protected override async Task<List<T>> LoadAsync(int id, params string[] args)
    {
        // comment
        var list = new List<T> { new T() };
        if (id is > 0 and < Max || args?.Length == 0) return null;
        foreach (var arg in args) Console.WriteLine($"{arg}: {id:F2}" + @"c:\x");
        for (int i = 0; i < 10; i++) { list[i] ??= default; }
        try { await Task.Delay(1); } catch (Exception e) when (e != null) { throw; } finally { }
        return list.Where(x => x != null).ToList();
    }
}
public enum Kind { One = 1, Two }
#if DEBUG
#endif
"#,
    ),
    (
        "python",
        r#"import os
from typing import Any
# comment
@dataclass(frozen=True)
class Item(Base):
    """doc"""
    name: str = "a\n"
    async def run(self, *args: int, **kwargs) -> dict[str, Any]:
        with open(f"{self.name!r}.txt", "rb") as f:
            data = [x ** 2 for x in range(10) if x % 2 == 0 and x is not None]
        try:
            print(len(data), r'\d+', 1.5e3, True)
        except (ValueError, KeyError) as e:
            raise RuntimeError("no") from e
        return {"a": lambda y: y + 1}
if __name__ == "__main__":
    main()
"#,
    ),
    (
        "sql",
        r#"-- comment
CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL DEFAULT 'a', at TIMESTAMP);
SELECT i.id, count(*) AS n FROM items i LEFT JOIN other o ON o.id = i.id
WHERE i.name LIKE '%x%' AND i.id IN (1, 2) GROUP BY i.id ORDER BY n DESC LIMIT 10;
INSERT INTO items (id, name) VALUES (1, 'b');
UPDATE items SET name = NULL WHERE id = 1;
"#,
    ),
    (
        "diff",
        "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@ fn\n same\n-old\n+new\n",
    ),
    (
        "toml",
        "# comment\n[package]\nname = \"a\"\nlist = [1, 2.5, true]\n[[bin]]\ndep = { version = \"1\", features = ['x'] }\n",
    ),
    (
        "yaml",
        "# comment\non:\n  push: { branches: [main] }\njobs:\n  - name: \"a\"\n    run: |\n      echo ${{ x }}\n    n: 1\n    ok: true\n",
    ),
    (
        "html",
        r##"<!DOCTYPE html>
<!-- comment -->
<html lang="en"><head><style>.a:hover { color: #fff; margin: 0 1px; }</style>
<script>const a = document.querySelector("#x"); a.onclick = () => { return 1; };</script></head>
<body><div class="a" style="color: red" hidden>text &amp; more<br/></div></body></html>
"##,
    ),
    (
        "css",
        r#"/* comment */
@import url("x.css");
:root { --bg: #112233; }
.a > #b:hover::before, a[href^="x"] { color: var(--bg); margin: 0 1.5rem !important; content: "x"; }
@media (max-width: 600px) { .a { transform: translate(-50%, 10px); transition: all 0.2s ease; } }
"#,
    ),
];
