import { readFileSync } from "node:fs";
import dark from "../../../assets/themes/dark.json";
import light from "../../../assets/themes/light.json";
import { html, raw } from "hono/html";
import type { HtmlEscapedString } from "hono/utils/html";

type Body = HtmlEscapedString | Promise<HtmlEscapedString>;

const SITE = "https://kune.codes";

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

function page(title: string, body: Body, footer?: Body, legal?: Body) {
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
                    ${legal ? html`<p class="legal">${legal}</p>` : ""}
                </main>
                <script>
                    const time = document.querySelector("time");
                    if (time) {
                        time.textContent = new Date(time.dateTime).toLocaleTimeString([], {
                            hour: "numeric", minute: "2-digit", second: "2-digit"
                        });
                    }
                    const email = document.querySelector("#email");
                    const error = document.querySelector("#email-error");
                    email?.addEventListener("invalid", (event) => {
                        event.preventDefault();
                        email.setAttribute("aria-invalid", "true");
                        error.textContent = "Enter a valid email address.";
                        email.focus();
                    });
                    email?.addEventListener("input", () => {
                        email.removeAttribute("aria-invalid");
                        error.textContent = "";
                    });
                    const form = document.querySelector("form");
                    if (form) {
                        const button = form.querySelector("button");
                        const label = button.textContent;
                        form.addEventListener("submit", (event) => {
                            if (button.disabled) return event.preventDefault();
                            button.disabled = true;
                            button.textContent = form.dataset.pending;
                        });
                        window.addEventListener("pageshow", () => {
                            button.disabled = false;
                            button.textContent = label;
                        });
                    }
                </script>
            </body>
        </html>`;
}

export function signInPage(requestId: string, githubEnabled: boolean, email = "", error = "") {
    return page(
        "Sign in to Kune",
        html`${githubEnabled
                ? html`<a class="button primary" href="/auth/github?request=${requestId}">${github} Continue with GitHub</a>
                      <div class="divider">or</div>`
                : ""}
            <form method="post" action="/auth/email" data-pending="Sending…">
                <input type="hidden" name="request" value="${requestId}" />
                <label for="email">Email address</label>
                <div class="field">
                    ${letter}
                    <input id="email" type="email" name="email" placeholder="you@example.com"
                        value="${email}" autocomplete="email" maxlength="254" required pattern=".+@.+[.].+"
                        aria-describedby="email-error" aria-invalid="${error ? "true" : "false"}" />
                </div>
                <p id="email-error" role="alert">${error}</p>
                <button class="button ${githubEnabled ? "" : "primary"}" type="submit">Send sign-in link</button>
            </form>`,
        html`${monitor} You’ll return to the desktop app after signing in`,
        html`By signing in you agree to our <a href="${SITE}/terms/" target="_blank">terms</a>.
            Our <a href="${SITE}/privacy/" target="_blank">privacy policy</a> says what we keep.`,
    );
}

export function checkEmailPage(requestId: string, email: string, expiresAt: Date, resent: boolean) {
    return page(
        "Check your email",
        html`<p>${resent ? "We sent another link to" : "We sent a sign-in link to"} <strong>${email}</strong>.</p>
            <p>Open the link on this computer to finish signing in to Kune.</p>
            <form method="post" action="/auth/email" data-pending="Sending…">
                <input type="hidden" name="request" value="${requestId}" />
                <input type="hidden" name="email" value="${email}" />
                <input type="hidden" name="resend" value="1" />
                <button class="button" type="submit">Resend link</button>
            </form>
            <a class="change-email" href="/auth/sign-in?request=${requestId}">Change email</a>`,
        html`${letter} <span>Link expires at <time datetime="${expiresAt.toISOString()}">${expiresAt.toUTCString()}</time></span>`,
    );
}

export function confirmEmailPage(token: string, email: string) {
    return page(
        "Sign in to Kune",
        html`<p>Continue as <strong>${email}</strong>.</p>
            <form method="post" action="/auth/email/verify" data-pending="Signing in…">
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
