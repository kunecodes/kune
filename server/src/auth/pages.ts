import { html, raw } from "hono/html";
import type { HtmlEscapedString } from "hono/utils/html";

type Body = HtmlEscapedString | Promise<HtmlEscapedString>;

const STYLE = `
* { box-sizing: border-box; }
body { margin: 0; min-height: 100vh; display: grid; place-items: center; background: #0f0f10; color: #e8e8ea;
  font: 15px/1.5 system-ui, -apple-system, "Segoe UI", sans-serif; }
main { width: 100%; max-width: 360px; padding: 32px 24px; }
h1 { font-size: 20px; font-weight: 600; margin: 0 0 6px; }
p { color: #9a9aa2; margin: 0 0 24px; }
a.button, button { display: block; width: 100%; padding: 10px 14px; border-radius: 8px; border: 1px solid #2c2c31;
  background: #1b1b1e; color: inherit; font: inherit; text-align: center; text-decoration: none; cursor: pointer; }
a.button:hover, button:hover { background: #242428; }
button.primary { background: #e8e8ea; color: #0f0f10; border-color: #e8e8ea; }
button.primary:hover { background: #fff; }
input { width: 100%; padding: 10px 12px; border-radius: 8px; border: 1px solid #2c2c31; background: #141416;
  color: inherit; font: inherit; margin-bottom: 10px; }
.divider { display: flex; align-items: center; gap: 12px; color: #6b6b73; font-size: 13px; margin: 20px 0; }
.divider::before, .divider::after { content: ""; flex: 1; height: 1px; background: #2c2c31; }
.error { color: #f0857d; }
`;

function page(title: string, body: Body) {
    return html`<!doctype html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <title>${title} · Kune</title>
                <style>
                    ${raw(STYLE)}
                </style>
            </head>
            <body>
                <main>${body}</main>
            </body>
        </html>`;
}

export function signInPage(requestId: string, githubEnabled: boolean) {
    return page(
        "Sign in",
        html`<h1>Sign in to Kune</h1>
            <p>Sync your settings and reach your other devices.</p>
            ${githubEnabled
                ? html`<a class="button" href="/auth/github?request=${requestId}">Continue with GitHub</a>
                      <div class="divider">or</div>`
                : ""}
            <form method="post" action="/auth/email">
                <input type="hidden" name="request" value="${requestId}" />
                <input type="email" name="email" placeholder="you@example.com" required autofocus />
                <button class="primary" type="submit">Email me a sign-in link</button>
            </form>`,
    );
}

export function checkEmailPage(email: string) {
    return page(
        "Check your email",
        html`<h1>Check your email</h1>
            <p>We sent a sign-in link to <strong>${email}</strong>. Open it on this computer to finish signing in.</p>`,
    );
}

export function confirmEmailPage(token: string, email: string) {
    return page(
        "Sign in",
        html`<h1>Sign in to Kune</h1>
            <p>Continue as <strong>${email}</strong>.</p>
            <form method="post" action="/auth/email/verify">
                <input type="hidden" name="token" value="${token}" />
                <button class="primary" type="submit">Sign in</button>
            </form>`,
    );
}

export function errorPage(message: string) {
    return page(
        "Sign-in failed",
        html`<h1>Sign-in failed</h1>
            <p class="error">${message}</p>
            <p>Go back to Kune and try again.</p>`,
    );
}
