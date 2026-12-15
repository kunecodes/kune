import { loadConfig } from "./config.ts";
import { connect, migrate } from "./db.ts";

const sql = connect(loadConfig().databaseUrl);
const applied = await migrate(sql);
console.log(applied.length > 0 ? `applied ${applied.join(", ")}` : "up to date");
await sql.close();
