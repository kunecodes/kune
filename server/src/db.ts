import { SQL } from "bun";
import { readdir } from "node:fs/promises";
import { join } from "node:path";

export type Db = SQL;

const MIGRATIONS_DIR = join(import.meta.dir, "..", "migrations");
const MIGRATION_LOCK = 7_234_001;

export function connect(url: string): Db {
    return new SQL(url);
}

export async function migrate(sql: Db): Promise<string[]> {
    const files = (await readdir(MIGRATIONS_DIR)).filter((name) => name.endsWith(".sql")).sort();
    const applied: string[] = [];
    await sql.begin(async (tx) => {
        await tx`select pg_advisory_xact_lock(${MIGRATION_LOCK})`;
        await tx`create table if not exists schema_migrations (
            name text primary key,
            applied_at timestamptz not null default now()
        )`;
        const done = new Set((await tx`select name from schema_migrations`).map((row: { name: string }) => row.name));
        for (const name of files) {
            if (done.has(name)) continue;
            await tx.unsafe(await Bun.file(join(MIGRATIONS_DIR, name)).text()).simple();
            await tx`insert into schema_migrations (name) values (${name})`;
            applied.push(name);
        }
    });
    return applied;
}
