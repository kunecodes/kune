# server

Backend for kune.codes. Bun + Hono, in `server/`. Entry point: `server/src/index.ts`.

## Commands

Run from `server/`:

```sh
bun install         # install dependencies
bun run dev         # watch mode (bun --hot)
bun run start       # run once
bun run typecheck   # bun check
bun fmt             # format
```

Listens on port `8787`.

## Routes

- `GET /health` → `{ "ok": true }`
