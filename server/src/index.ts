import { Hono } from "hono";

const app = new Hono();

app.get("/health", (c) => c.json({ ok: true }));

export default {
    port: 8787,
    fetch: app.fetch
};
