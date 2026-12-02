# @kunecodes/shared

Code shared by `apps/server` and the `apps/desktop` frontend.

## What belongs here

Only:

- **Types**: TypeScript types and interfaces
- **Zod schemas**: for validation, and to derive types with `z.infer`
- **Constants**: plain values shared across apps

## Rules

- **The only dependency is `zod`.** Don't add any other package.
- **No runtime-specific imports.** That means no Bun APIs (`bun`, `Bun.*`), no Node built-ins (`node:*`, `fs`, `path`, …) and no DOM globals (`window`, `document`, …). The package has to run unchanged on both the server and the desktop frontend.
- **No app logic.** Don't put side effects, I/O or stateful code here. Code that needs a runtime belongs in the app that uses it.
