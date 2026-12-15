import { createApp } from "./app.ts";
import { loadConfig } from "./config.ts";
import { connect, migrate } from "./db.ts";
import { createMailer } from "./email.ts";

const config = loadConfig();
const sql = connect(config.databaseUrl);
const applied = await migrate(sql);
if (applied.length > 0) console.log(`[db] applied ${applied.join(", ")}`);
if (!config.github) console.log("[auth] GITHUB_CLIENT_ID / GITHUB_CLIENT_SECRET not set; GitHub sign-in is off");

const app = createApp(sql, config, createMailer(config));

export default {
    port: config.port,
    fetch: app.fetch,
};
