# packages/shared

`@kunecodes/shared` — types, Zod schemas and constants shared by server and desktop.

## Rules

- Holds ONLY types, Zod schemas and constants. The only dependency is `zod`.
- No Bun, Node or DOM imports — it must run in both server and desktop frontend. Its tsconfig loads no ambient types (`lib: ["ESNext"]`, `types: []`) to enforce this.
- No build step: `exports` points at `src/index.ts`. Re-export new modules from `src/index.ts`.
- Schema and inferred type share a name (`export const X = z.object(...)` + `export type X = z.infer<typeof X>`).
- Wire protocol lives in `src/protocol/messages.ts` (`ClientMessage` / `ServerMessage`, discriminated on `type`).

## Commands

- `bun run --cwd packages/shared typecheck` — type check the shared package
