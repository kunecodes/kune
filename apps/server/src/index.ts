import { app } from "@/app";
import { env } from "@/env";

const server = Bun.serve({
  hostname: env.HOST,
  port: env.PORT,
  fetch: app.fetch,
});

console.log(`Server listening on ${server.url}`);
