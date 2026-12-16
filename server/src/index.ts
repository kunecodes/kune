import { createApp, serve } from "./app.ts";
import { loadConfig } from "./config.ts";
import { connect, migrate } from "./db.ts";
import { createMailer } from "./email.ts";
import { Relay } from "./relay.ts";

const config = loadConfig();
const sql = connect(config.databaseUrl);
const applied = await migrate(sql);
if (applied.length > 0) console.log(`[db] applied ${applied.join(", ")}`);
if (!config.github) console.log("[auth] GITHUB_CLIENT_ID / GITHUB_CLIENT_SECRET not set; GitHub sign-in is off");

const relay = new Relay(sql);
const app = createApp(sql, config, createMailer(config), relay);

export default {
    port: config.port,
    ...serve(app, relay),
};
