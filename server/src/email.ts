import type { Config } from "./config.ts";

export interface Mailer {
    sendSignInLink(to: string, link: string): Promise<void>;
}

export function createMailer(config: Config): Mailer {
    const apiKey = config.resendApiKey;
    if (!apiKey) {
        return {
            async sendSignInLink(to, link) {
                console.log(`[email] RESEND_API_KEY is not set; sign-in link for ${to}: ${link}`);
            },
        };
    }
    return {
        async sendSignInLink(to, link) {
            const response = await fetch("https://api.resend.com/emails", {
                method: "POST",
                headers: { Authorization: `Bearer ${apiKey}`, "Content-Type": "application/json" },
                body: JSON.stringify({
                    from: config.emailFrom,
                    to,
                    subject: "Sign in to Kune",
                    text: `Sign in to Kune:\n\n${link}\n\nThe link works once and expires in 15 minutes. If you didn't ask for it, ignore this email.`,
                }),
            });
            if (!response.ok) throw new Error(`Resend returned ${response.status}: ${await response.text()}`);
        },
    };
}
