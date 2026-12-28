import { createApp } from "./app.ts";
import { deleteOldSignIns } from "./auth/accounts.ts";
import { loadConfig } from "./config.ts";
import { connect, migrate } from "./db.ts";
import { createMailer } from "./email.ts";
import { MINUTE } from "./limits.ts";
import { createRelay } from "./relay/relay.ts";

const config = loadConfig();
const sql = connect(config.databaseUrl);
const applied = await migrate(sql);
if (applied.length > 0) console.log(`[db] applied ${applied.join(", ")}`);
if (!config.github) console.log("[auth] GITHUB_CLIENT_ID / GITHUB_CLIENT_SECRET not set; GitHub sign-in is off");

const relay = createRelay(sql);
const app = createApp(sql, config, createMailer(config), relay);

const cleanUp = () => deleteOldSignIns(sql).catch((error) => console.error("[auth] deleting old sign-ins:", error));
cleanUp();
setInterval(cleanUp, 60 * MINUTE);

for (const signal of ["SIGINT", "SIGTERM"] as const) {
    process.on(signal, () => {
        relay.close();
        setTimeout(() => process.exit(0), 200);
    });
}

export default {
    port: config.port,
    fetch: app.fetch,
    websocket: relay.websocket,
};
