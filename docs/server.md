# apps/server

`@kunecodes/server` — the Hono server on Bun.

## Stack

- Hono on Bun (`Bun.serve`), entry `apps/server/src/index.ts`
- `src/app.ts` — the Hono app and routes
- `src/env.ts` — env vars validated with Zod (exits on invalid)

## Env

- `NODE_ENV`, `HOST` (default `127.0.0.1`), `PORT` (default `3000`)
- Bun auto-loads `apps/server/.env` (gitignored). Keep `.env.example` in sync when adding vars.

## Commands

Run from the repo root.

- `bun server dev` — run the server in watch mode (`bun server start` without watch)
- `bun server typecheck` — type check the server
