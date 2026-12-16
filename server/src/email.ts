import { html } from "hono/html";
import type { Config } from "./config.ts";

export interface Mailer {
    sendSignInLink(to: string, link: string, expiresAt: Date): Promise<void>;
}

export function signInEmail(link: string, expiresAt: Date) {
    const deadline = expiresAt.toUTCString();
    const instructions = "Open this link on the computer where you started signing in.";
    const expiry = `The link works once and expires at ${deadline}.`;
    const notice = "If you didn’t request this email, you can ignore it.";
    return {
        subject: "Sign in to Kune",
        text: `Sign in to Kune\n\n${instructions}\n\n${link}\n\n${expiry}\n\n${notice}`,
        html: html`<!doctype html>
            <html lang="en">
                <body style="margin:0;padding:32px 16px;background:#131315;color:#ededee;font:15px/1.5 Arial,sans-serif">
                    <div style="max-width:400px;margin:auto;padding:28px;background:#18181a;border:1px solid #2e2e32;border-radius:16px">
                        <h1 style="margin:0;font-size:22px;letter-spacing:-0.5px">Sign in to Kune</h1>
                        <p>${instructions}</p>
                        <a href="${link}" style="display:block;padding:11px;background:#e6eeee;color:#131315;text-align:center;text-decoration:none;font-weight:bold;border-radius:8px">Continue to Kune</a>
                        <p style="font-size:13px;color:#b8b8bf">${expiry}</p>
                        <p style="margin:20px 0 0;padding-top:16px;border-top:1px solid #2e2e32;font-size:13px;color:#b8b8bf">${notice}</p>
                    </div>
                </body>
            </html>`.toString(),
    };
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
        async sendSignInLink(to, link, expiresAt) {
            const response = await fetch("https://api.resend.com/emails", {
                method: "POST",
                headers: { Authorization: `Bearer ${apiKey}`, "Content-Type": "application/json" },
                body: JSON.stringify({
                    from: config.emailFrom,
                    to,
                    ...signInEmail(link, expiresAt),
                }),
            });
            if (!response.ok) throw new Error(`Resend returned ${response.status}: ${await response.text()}`);
        },
    };
}
