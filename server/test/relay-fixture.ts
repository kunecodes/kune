// The real relay for `crates/remote/tests/real_relay.rs`, on TEST_DATABASE_URL (migrated, not
// wiped). Prints `{ url }`, then for each stdin line `{ email, id, key }` signs that device in
// and prints `{ account, token }`. Exits when stdin closes.
import { createApp } from "../src/app.ts";
import { loadConfig } from "../src/config.ts";
import { connect, migrate } from "../src/db.ts";
import { createRelay } from "../src/relay/relay.ts";
import { signInDevice } from "./sign-in.ts";

const databaseUrl = Bun.env.TEST_DATABASE_URL;
if (!databaseUrl) throw new Error("TEST_DATABASE_URL is not set");
const sql = connect(databaseUrl);
await migrate(sql);
const relay = createRelay(sql);
const config = loadConfig({ DATABASE_URL: databaseUrl, PUBLIC_URL: "http://kune.test" });
const app = createApp(sql, config, { sendSignInLink: async () => {} }, relay);
const server = Bun.serve({ port: 0, fetch: app.fetch, websocket: relay.websocket });
console.log(JSON.stringify({ url: `ws://127.0.0.1:${server.port}/relay/v1` }));

for await (const line of console) {
    const { email, id, key } = JSON.parse(line);
    const { userId, token } = await signInDevice(app, sql, email, id, { public_key: key });
    console.log(JSON.stringify({ account: userId, token }));
}

relay.close();
server.stop(true);
await sql.close();
