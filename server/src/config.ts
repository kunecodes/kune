export interface Config {
    port: number;
    databaseUrl: string;
    publicUrl: string;
    github: { clientId: string; clientSecret: string } | null;
    resendApiKey: string | null;
    emailFrom: string;
    emailsPerDay: number;
}

export function loadConfig(env: Record<string, string | undefined> = Bun.env): Config {
    const databaseUrl = env.DATABASE_URL;
    if (!databaseUrl) throw new Error("DATABASE_URL is not set");
    const emailsPerDay = Number(env.EMAILS_PER_DAY || 100);
    if (!Number.isInteger(emailsPerDay) || emailsPerDay < 0) throw new Error("EMAILS_PER_DAY isn't a number");
    const clientId = env.GITHUB_CLIENT_ID;
    const clientSecret = env.GITHUB_CLIENT_SECRET;
    return {
        port: Number(env.PORT ?? 8787),
        databaseUrl,
        publicUrl: (env.PUBLIC_URL ?? "http://localhost:8787").replace(/\/$/, ""),
        github: clientId && clientSecret ? { clientId, clientSecret } : null,
        resendApiKey: env.RESEND_API_KEY || null,
        emailFrom: env.EMAIL_FROM ?? "Kune <login@kune.codes>",
        emailsPerDay,
    };
}
