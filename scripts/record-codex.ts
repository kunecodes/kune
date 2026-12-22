// Records `codex app-server` sessions as host test fixtures: `<name>.jsonl` is what Codex
// printed, `<name>.stdin.jsonl` what we wrote, both with paths and account details scrubbed.
//
//   bun scripts/record-codex.ts [scenario ...]   (none: all)
//   bun scripts/record-codex.ts --out <dir> ...
//
// Runs real turns against the signed-in account, so it costs a little usage.

import { spawn } from "bun";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from "node:fs";
import { homedir, hostname, tmpdir } from "node:os";
import { join, resolve } from "node:path";

const args = process.argv.slice(2);
const outFlag = args.indexOf("--out");
const outDir = resolve(
  outFlag >= 0 ? args.splice(outFlag, 2)[1] : join(import.meta.dir, "../crates/host/tests/fixtures/codex"),
);
const codex = process.env.CODEX_BIN ?? "codex";
const MODEL = process.env.CODEX_MODEL ?? "gpt-6-luna";
const EFFORT = process.env.CODEX_EFFORT ?? "low";
const TIMEOUT_MS = 180_000;

type Json = any;
type Line = { dir: "in" | "out"; text: string };

class Session {
  lines: Line[] = [];
  stderr = "";
  private nextId = 0;
  private pending = new Map<number, (msg: Json) => void>();
  private waiters: { pred: (msg: Json) => boolean; resolve: (msg: Json) => void }[] = [];
  private seen: Json[] = [];
  private proc;
  onServerRequest: (msg: Json) => Json | undefined | Promise<Json | undefined> = () => undefined;

  constructor(cwd: string) {
    this.proc = spawn([codex, "app-server"], {
      cwd,
      stdin: "pipe",
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, RUST_LOG: process.env.RUST_LOG ?? "warn" },
    });
    this.read();
    (async () => {
      for await (const chunk of this.proc.stderr) this.stderr += new TextDecoder().decode(chunk);
    })();
  }

  private async read() {
    let buf = "";
    for await (const chunk of this.proc.stdout) {
      buf += new TextDecoder().decode(chunk);
      let nl;
      while ((nl = buf.indexOf("\n")) >= 0) {
        const text = buf.slice(0, nl).replace(/\r$/, "");
        buf = buf.slice(nl + 1);
        if (!text.trim()) continue;
        this.lines.push({ dir: "out", text });
        let msg: Json;
        try {
          msg = JSON.parse(text);
        } catch {
          continue;
        }
        this.handle(msg);
      }
    }
  }

  private async handle(msg: Json) {
    if (msg.id !== undefined && msg.method === undefined) {
      this.pending.get(msg.id)?.(msg);
      this.pending.delete(msg.id);
      return;
    }
    if (msg.id !== undefined && msg.method !== undefined) {
      const result = await this.onServerRequest(msg);
      if (result !== undefined) this.send({ id: msg.id, result });
    }
    this.seen.push(msg);
    this.waiters = this.waiters.filter((w) => {
      if (!w.pred(msg)) return true;
      w.resolve(msg);
      return false;
    });
  }

  send(msg: Json) {
    const text = JSON.stringify(msg);
    this.lines.push({ dir: "in", text });
    this.proc.stdin.write(text + "\n");
    this.proc.stdin.flush();
  }

  async request(method: string, params: Json): Promise<Json> {
    const id = this.nextId++;
    const reply = new Promise<Json>((resolve) => this.pending.set(id, resolve));
    this.send({ id, method, params });
    return timeout(reply, `${method} reply`);
  }

  notify(method: string, params?: Json) {
    this.send(params === undefined ? { method } : { method, params });
  }

  // The first message matching `pred` from now on, or an earlier one if `past`.
  waitFor(pred: (msg: Json) => boolean, what: string, past = false): Promise<Json> {
    if (past) {
      const found = this.seen.find(pred);
      if (found) return Promise.resolve(found);
    }
    return timeout(new Promise((resolve) => this.waiters.push({ pred, resolve })), what);
  }

  method(name: string, past = false) {
    return this.waitFor((m) => m.method === name, name, past);
  }

  async close() {
    this.proc.stdin.end();
    const exited = await Promise.race([this.proc.exited, sleep(3000).then(() => null)]);
    if (exited === null) this.proc.kill();
    await this.proc.exited;
  }
}

function timeout<T>(p: Promise<T>, what: string): Promise<T> {
  return Promise.race([
    p,
    sleep(TIMEOUT_MS).then(() => {
      throw new Error(`timed out waiting for ${what}`);
    }),
  ]);
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function initialize(s: Session) {
  const reply = await s.request("initialize", {
    clientInfo: { name: "kune", title: "Kune", version: "0.0.0" },
    capabilities: { experimentalApi: true, requestAttestation: false },
  });
  if (reply.error) throw new Error(`initialize: ${JSON.stringify(reply.error)}`);
  s.notify("initialized");
  return reply.result;
}

function text(t: string) {
  return { type: "text", text: t, text_elements: [] };
}

async function startThread(s: Session, cwd: string, extra: Json = {}) {
  const reply = await s.request("thread/start", {
    cwd,
    approvalPolicy: "never",
    sandbox: "workspace-write",
    ...(MODEL ? { model: MODEL } : {}),
    ...extra,
  });
  if (reply.error) throw new Error(`thread/start: ${JSON.stringify(reply.error)}`);
  return reply.result.thread.id as string;
}

async function turn(s: Session, threadId: string, input: Json[], extra: Json = {}) {
  const done = s.method("turn/completed");
  const reply = await s.request("turn/start", { threadId, input, effort: EFFORT, ...extra });
  if (reply.error) return { reply, completed: null };
  return { reply, completed: await done };
}

type Ctx = { s: Session; cwd: string; state: Json };
type Scenario = { name: string; run: (ctx: Ctx) => Promise<void>; needs?: string };

const decisions = (list: Json[]) => {
  let i = 0;
  return (msg: Json) => {
    if (msg.method.endsWith("/requestApproval")) return { decision: list[Math.min(i++, list.length - 1)] };
    return undefined;
  };
};

const scenarios: Scenario[] = [
  {
    name: "meta",
    async run({ s }) {
      await s.request("account/read", { refreshToken: false });
      await s.request("model/list", {});
      await s.request("skills/list", {});
      await s.request("config/read", {});
    },
  },
  {
    name: "plain",
    async run({ s, cwd, state }) {
      const thread = await startThread(s, cwd);
      state.plainThread = thread;
      await turn(s, thread, [text("Reply with exactly: hello")]);
      await turn(s, thread, [text("Now reply with exactly: bye")]);
    },
  },
  {
    name: "resume",
    needs: "plain",
    async run({ s, cwd, state }) {
      // An active goal would go on at once, so Kune looks for one first.
      await s.request("thread/goal/get", { threadId: state.plainThread });
      const reply = await s.request("thread/resume", { threadId: state.plainThread, cwd });
      if (reply.error) throw new Error(`thread/resume: ${JSON.stringify(reply.error)}`);
      await turn(s, state.plainThread, [text("What was the first word you replied with? One word.")]);
    },
  },
  {
    name: "reasoning",
    async run({ s, cwd }) {
      const thread = await startThread(s, cwd);
      await turn(s, thread, [text("Is 391 prime? Think it through, then answer yes or no.")], {
        effort: "high",
        summary: "detailed",
      });
    },
  },
  {
    name: "tool_call",
    async run({ s, cwd }) {
      const thread = await startThread(s, cwd);
      await turn(s, thread, [
        text(
          "Run `git status --short` and `cat does-not-exist.txt` as two separate commands, then create notes.txt containing the line `hi`, then tell me what you did in one sentence.",
        ),
      ]);
    },
  },
  {
    name: "approval",
    async run({ s, cwd }) {
      s.onServerRequest = decisions(["accept", "decline", "acceptForSession", "acceptForSession"]);
      const thread = await startThread(s, cwd, { approvalPolicy: "untrusted", sandbox: "read-only" });
      await turn(s, thread, [text("Run `git log --oneline -1` and tell me the commit subject.")]);
      await turn(s, thread, [text("Run `git branch --show-current`. If you can't, just say so.")]);
      await turn(s, thread, [text("Create a file a.txt containing `a`, then run `git status --short`.")]);
      await turn(s, thread, [text("Create a file b.txt containing `b`, then run `git status --short` again.")]);
    },
  },
  {
    name: "interrupt",
    async run({ s, cwd }) {
      const thread = await startThread(s, cwd);
      const done = s.method("turn/completed");
      const reply = await s.request("turn/start", {
        threadId: thread,
        input: [text("Write a 1500 word story about a lighthouse keeper. No tools.")],
        effort: EFFORT,
      });
      const turnId = reply.result.turn.id;
      let deltas = 0;
      await s.waitFor((m) => m.method === "item/agentMessage/delta" && ++deltas >= 10, "10 deltas");
      await s.request("turn/interrupt", { threadId: thread, turnId });
      await done;
    },
  },
  {
    name: "interrupt_approval",
    async run({ s, cwd }) {
      let approval: Json;
      s.onServerRequest = (msg) => {
        approval = msg;
        return undefined;
      };
      const thread = await startThread(s, cwd, { approvalPolicy: "untrusted", sandbox: "read-only" });
      const done = s.method("turn/completed");
      const reply = await s.request("turn/start", {
        threadId: thread,
        input: [text("Run `git log --oneline -1`.")],
        effort: EFFORT,
      });
      await s.waitFor((m) => m.method?.endsWith("/requestApproval"), "an approval");
      await s.request("turn/interrupt", { threadId: thread, turnId: reply.result.turn.id });
      await Promise.race([done, sleep(5000)]);
      await sleep(1000);
      void approval;
    },
  },
  {
    name: "error",
    async run({ s, cwd }) {
      const thread = await startThread(s, cwd);
      await turn(s, thread, [text("hello")], { model: "no-such-model-kune" });
      await sleep(1000);
    },
  },
  {
    name: "image",
    async run({ s, cwd }) {
      const thread = await startThread(s, cwd);
      await turn(s, thread, [text("What color is this image? One word."), { type: "localImage", path: join(cwd, "red.png") }]);
    },
  },
  {
    name: "image_generation",
    async run({ s, cwd }) {
      const thread = await startThread(s, cwd);
      await turn(s, thread, [
        text("Generate one small, simple image of a red square on white with your image generation tool, then say done. Don't copy or edit any files."),
      ]);
    },
  },
  {
    name: "background",
    async run({ s, cwd }) {
      let ended = 0;
      const both = s.waitFor(
        (m) => m.method === "item/completed" && m.params.item.type === "commandExecution" && ++ended === 2,
        "both commands",
      );
      const thread = await startThread(s, cwd, { sandbox: "danger-full-access" });
      await turn(s, thread, [
        text(
          "Start two commands with your exec tool, each as its own call with a yield time of 1 second so it keeps running in the background: `sleep 25; echo built` and `sleep 28; exit 3`. Don't wait for them or poll them. Then reply with exactly: started",
        ),
      ]);
      await both;
    },
  },
  {
    name: "compact",
    async run({ s, cwd }) {
      const thread = await startThread(s, cwd);
      await turn(s, thread, [text("Reply with exactly: ok")]);
      const done = s.method("turn/completed");
      const reply = await s.request("thread/compact/start", { threadId: thread });
      if (!reply.error) await done;
      await sleep(1000);
    },
  },
  {
    name: "goal",
    async run({ s, cwd }) {
      const thread = await startThread(s, cwd);
      const set = async (objective: string) => {
        await s.request("thread/settings/update", { threadId: thread, model: MODEL, effort: EFFORT });
        await s.request("thread/goal/set", { threadId: thread, objective, status: "active", origin: "user" });
      };
      const complete = s.waitFor((m) => m.params?.goal?.status === "complete", "the goal");
      await set("Say apple, end your turn, and say pear in your next one. Reached once both are said. No tools but the goal's.");
      await complete;
      await s.method("turn/completed");
      let turns = 0;
      const third = s.waitFor((m) => m.method === "turn/started" && ++turns === 3, "three turns");
      await set("Count to 500, one number per turn: end your turn after every number. No tools but the goal's.");
      const turnId = (await third).params.turn.id;
      const done = s.method("turn/completed");
      await s.request("thread/goal/clear", { threadId: thread, origin: "user" });
      await s.request("turn/interrupt", { threadId: thread, turnId });
      await done;
      await turn(s, thread, [text("Reply with exactly: hello")]);
      await sleep(1000);
    },
  },
  {
    name: "review",
    async run({ s, cwd }) {
      const thread = await startThread(s, cwd, { sandbox: "read-only" });
      await turn(s, thread, [text("Reply with exactly: ok")]);
      const file = join(cwd, "math.js");
      writeFileSync(file, "export function average(xs) {\n  return xs.reduce((a, b) => a + b, 0) / (xs.length - 1);\n}\n");
      try {
        const done = s.method("turn/completed");
        const reply = await s.request("review/start", { threadId: thread, target: { type: "uncommittedChanges" } });
        if (!reply.error) await done;
        await sleep(1000);
      } finally {
        rmSync(file, { force: true });
      }
    },
  },
  {
    name: "question",
    async run({ s, cwd }) {
      s.onServerRequest = (msg) => {
        if (msg.method !== "item/tool/requestUserInput") return decisions(["decline"])(msg);
        const answers: Json = {};
        for (const q of msg.params.questions) {
          const first = q.options?.[0]?.label;
          answers[q.id] = { answers: [first ?? "Blue"] };
        }
        return { answers };
      };
      // Outside Plan mode Codex asks in an agentMessage (`questions`, `delivery: "async"`) and
      // sleeps until the answer is steered into the running turn.
      const thread = await startThread(s, cwd);
      const done = s.method("turn/completed");
      const reply = await s.request("turn/start", {
        threadId: thread,
        input: [text("Ask me which color I prefer (red or blue), wait for my answer, then reply with it.")],
        effort: EFFORT,
      });
      const turnId = reply.result.turn.id;
      await s.waitFor((m) => m.method === "item/completed" && m.params.item.questions?.length, "a question");
      await s.request("turn/steer", { threadId: thread, expectedTurnId: turnId, input: [text("Blue")] });
      await done;
    },
  },
];

// A 1×1 red PNG.
const RED_PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC",
  "base64",
);

function makeRepo(): string {
  const dir = mkdtempSync(join(tmpdir(), "kune-codex-"));
  writeFileSync(join(dir, "README.md"), "# demo\n");
  writeFileSync(join(dir, "red.png"), RED_PNG);
  const git = (...a: string[]) => Bun.spawnSync(["git", ...a], { cwd: dir });
  git("init", "-q", "-b", "main");
  git("-c", "user.name=Kune", "-c", "user.email=kune@example.com", "add", ".");
  git("-c", "user.name=Kune", "-c", "user.email=kune@example.com", "commit", "-q", "-m", "Initial commit");
  return dir;
}

function scrubber(cwd: string, account: Json): (text: string) => string {
  const pairs: [string, string][] = [];
  const add = (from: string | undefined, to: string) => {
    if (!from) return;
    pairs.push([from, to]);
    const escaped = JSON.stringify(from).slice(1, -1);
    if (escaped !== from) pairs.push([escaped, JSON.stringify(to).slice(1, -1)]);
    if (from.includes("\\")) pairs.push([from.replaceAll("\\", "/"), to.replaceAll("\\", "/")]);
  };
  const win = process.platform === "win32";
  const real = Bun.spawnSync(["git", "rev-parse", "--show-toplevel"], { cwd }).stdout.toString().trim();
  add(cwd, win ? "C:\\repo" : "/tmp/repo");
  if (real && real !== cwd) add(win ? real.replaceAll("/", "\\") : real, win ? "C:\\repo" : "/tmp/repo");
  add(homedir(), win ? "C:\\Users\\me" : "/Users/me");
  add(hostname(), "kune-host");
  const user = homedir().split(/[\\/]/).pop();
  const email = account?.account?.email;
  add(email, "me@example.com");
  return (text) => {
    let out = text;
    for (const [from, to] of pairs.sort((a, b) => b[0].length - a[0].length)) out = out.replaceAll(from, to);
    if (user && user.length > 3) out = out.replaceAll(user, "me");
    // A generated picture is megabytes of base64.
    out = out.replace(/"(?:iVBOR|\/9j\/|UklGR)[A-Za-z0-9+/=]{1000,}"/g, `"${RED_PNG.toString("base64")}"`);
    return out.replace(/S-1-5-21-[\d-]+/g, "S-1-5-21-0-0-0-1001");
  };
}

async function main() {
  const wanted = args.length ? args : scenarios.map((s) => s.name);
  const unknown = wanted.filter((w) => !scenarios.some((s) => s.name === w));
  if (unknown.length) throw new Error(`unknown scenarios: ${unknown.join(", ")}`);
  mkdirSync(outDir, { recursive: true });

  const cwd = makeRepo();
  const state: Json = {};
  let account: Json;
  {
    const s = new Session(cwd);
    await initialize(s);
    account = (await s.request("account/read", { refreshToken: false })).result;
    await s.close();
  }
  const scrub = scrubber(cwd, account);
  const order = scenarios.filter((sc) => wanted.includes(sc.name) || wanted.some((w) => scenarios.find((x) => x.name === w)?.needs === sc.name));

  for (const sc of order) {
    process.stdout.write(`${sc.name}... `);
    const s = new Session(cwd);
    let failed: unknown;
    try {
      await initialize(s);
      await sc.run({ s, cwd, state });
    } catch (err) {
      failed = err;
    }
    await s.close();
    const outLines = s.lines.filter((l) => l.dir === "out").map((l) => scrub(l.text));
    const inLines = s.lines.filter((l) => l.dir === "in").map((l) => scrub(l.text));
    if (wanted.includes(sc.name)) {
      writeFileSync(join(outDir, `${sc.name}.jsonl`), outLines.join("\n") + "\n");
      writeFileSync(join(outDir, `${sc.name}.stdin.jsonl`), inLines.join("\n") + "\n");
    }
    if (failed) {
      const log = join(tmpdir(), `kune-codex-${sc.name}.stderr.log`);
      writeFileSync(log, s.stderr);
      console.log(`failed: ${failed} (stderr: ${log})`);
    } else {
      console.log(`${outLines.length} lines`);
    }
  }
  rmSync(cwd, { recursive: true, force: true });
}

await main();
