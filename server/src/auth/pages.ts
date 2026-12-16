import { readFileSync } from "node:fs";
import dark from "../../../assets/themes/dark.json";
import light from "../../../assets/themes/light.json";
import { html, raw } from "hono/html";
import type { HtmlEscapedString } from "hono/utils/html";

type Body = HtmlEscapedString | Promise<HtmlEscapedString>;

function asset(path: string) {
    return readFileSync(new URL(path, import.meta.url), "utf8");
}

function icon(path: string) {
    return html`<span aria-hidden="true">${raw(asset(path))}</span>`;
}

const logo = `data:image/svg+xml,${encodeURIComponent(asset("../../../assets/logo/logo.svg"))}`;
const github = icon("./github.svg");
const letter = icon("../../../assets/icons/letter.svg");
const monitor = icon("../../../assets/icons/monitor.svg");
const warning = icon("../../../assets/icons/danger.svg");

function palette(colors: typeof dark.colors) {
    return Object.entries(colors).map(([name, value]) => `--${name}: ${value};`).join("\n");
}

const style = raw(`
    :root { color-scheme: dark; ${palette(dark.colors)} }
    @media (prefers-color-scheme: light) {
        :root { color-scheme: light; ${palette(light.colors)} }
    }
    ${asset("./pages.css")}
`);

function page(title: string, body: Body, footer?: Body) {
    return html`<!doctype html>
        <html lang="en">
            <head>
                <meta charset="utf-8" />
                <meta name="viewport" content="width=device-width, initial-scale=1" />
                <title>${title.includes("Kune") ? title : `${title} · Kune`}</title>
                <link rel="icon" href="${logo}" />
                <style>${style}</style>
            </head>
            <body>
                <main>
                    <div class="panel">
                        <img src="${logo}" width="44" height="44" alt="" />
                        <h1>${title}</h1>
                        ${body}
                    </div>
                    ${footer ? html`<footer>${footer}</footer>` : ""}
                </main>
            </body>
        </html>`;
}

export function signInPage(requestId: string, githubEnabled: boolean) {
    return page(
        "Sign in to Kune",
        html`${githubEnabled
                ? html`<a class="button primary" href="/auth/github?request=${requestId}">${github} Continue with GitHub</a>
                      <div class="divider">or</div>`
                : ""}
            <form method="post" action="/auth/email">
                <input type="hidden" name="request" value="${requestId}" />
                <label for="email">Email address</label>
                <div class="field">
                    ${letter}
                    <input id="email" type="email" name="email" placeholder="you@example.com"
                        autocomplete="email" maxlength="254" required />
                </div>
                <button class="button ${githubEnabled ? "" : "primary"}" type="submit">Send sign-in link</button>
            </form>`,
        html`${monitor} You’ll return to the desktop app after signing in`,
    );
}

export function checkEmailPage(email: string, expiresInMinutes: number) {
    return page(
        "Check your email",
        html`<p>We sent a sign-in link to <strong>${email}</strong>.</p>
            <p>Open the link on this computer to finish signing in to Kune.</p>`,
        html`${letter} The link expires in ${expiresInMinutes} minutes.`,
    );
}

export function confirmEmailPage(token: string, email: string) {
    return page(
        "Sign in to Kune",
        html`<p>Continue as <strong>${email}</strong>.</p>
            <form method="post" action="/auth/email/verify">
                <input type="hidden" name="token" value="${token}" />
                <button class="button primary" type="submit">Sign in</button>
            </form>`,
    );
}

export function errorPage(message: string) {
    return page(
        "Sign-in failed",
        html`<p class="error">${warning} ${message}</p>
            <p>Go back to Kune and try again.</p>`,
    );
}
