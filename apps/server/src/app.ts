import { API_VERSION } from "@kunecodes/shared";
import { Hono } from "hono";

export const app = new Hono();

app.get("/health", (c) => c.json({ ok: true, apiVersion: API_VERSION }));
