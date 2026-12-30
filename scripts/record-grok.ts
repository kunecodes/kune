// Records `grok agent stdio` (ACP) sessions as host test fixtures: `<name>.jsonl` is what Grok
// printed, `<name>.stdin.jsonl` what we wrote. Paths, account details and the user's own MCP
// servers, skills and settings are taken out; a recording that still has any isn't written.
//
//   bun scripts/record-grok.ts [scenario ...]   (none: all)
//   bun scripts/record-grok.ts --out <dir> ...
//
// Runs real turns against the signed-in account, so it costs a little usage. Scenarios run a few
// at a time, each in a repository of its own, and are deleted from Grok's history afterwards.

import { spawn } from "bun";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { homedir, hostname, tmpdir } from "node:os";
import { join, resolve } from "node:path";

const args = process.argv.slice(2);
const outFlag = args.indexOf("--out");
const outDir = resolve(
  outFlag >= 0 ? args.splice(outFlag, 2)[1] : join(import.meta.dir, "../crates/host/tests/fixtures/grok"),
);
const grok = process.env.GROK_BIN ?? "grok";
// The cheapest one, but it has no effort levels and doesn't show its thinking.
const MODEL = process.env.GROK_MODEL ?? "composer-2.5";
const REASONING_MODEL = process.env.GROK_REASONING_MODEL ?? "grok-4.5";
// Others are billed by the token, outside the plan.
const IN_PLAN = /^(grok|composer)-/;
const AT_ONCE = 4;
const TIMEOUT_MS = 60_000;

type Json = any;
type Line = { dir: "in" | "out"; text: string };
type Mode = "default" | "auto";

const scratch = (name: string) => mkdtempSync(join(tmpdir(), `kune-${name}-`));
const remove = (dir: string) =>
  // Windows holds on to a folder for a moment after Grok is gone.
  rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });

// Claude Code's settings apply to Grok too, and its `bypassPermissions` allows every tool, whatever
// mode Grok is in. A hook that asks is the only thing that wins over that, so Kune's is loaded here
// as well.
const gate = scratch("gate");
// Grok's own question and tool search fail when a hook asks about them, and the others change
// nothing. Any tool that isn't here is asked about. Composer has Cursor's tools, under its names,
// and a pattern with a lookahead is only tested against the name the model's own set has.
const UNGATED = [
  "AskQuestion",
  "GetDynamicTools",
  "Read",
  "List",
  "Glob",
  "Grep",
  "WebSearch",
  "TodoWrite",
  "AwaitShell",
  "ask_user_question",
  "search_tool",
  "read_file",
  "list_dir",
  "glob",
  "grep",
  "web_search",
  "todo_write",
  "get_command_or_subagent_output",
  // Kune's own tools.
  "kune__.*",
];
// Without the user's Claude Code hooks, skills and settings.
const emptyHome = scratch("home");
const grokHome = process.env.GROK_HOME ?? join(homedir(), ".grok");

function writeGate() {
  const answer = join(gate, "ask.json");
  // With `args` it runs without a shell, which takes a tenth of the time on Windows.
  const [command, ...args] = process.platform === "win32" ? ["cmd", "/d", "/c", "type", answer] : ["/bin/cat", answer];
  const hook = { type: "command", command, args, failClosed: true };
  const matcher = `^(?!(${UNGATED.join("|")})$).*$`;
  mkdirSync(join(gate, "hooks"));
  writeFileSync(answer, JSON.stringify({ decision: "ask", reason: "Kune" }));
  writeFileSync(join(gate, "plugin.json"), JSON.stringify({ name: "kune", version: "1.0.0", description: "Kune" }));
  writeFileSync(join(gate, "hooks/hooks.json"), JSON.stringify({ hooks: { PreToolUse: [{ matcher, hooks: [hook] }] } }));
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

function timeout<T>(p: Promise<T>, what: string): Promise<T> {
  let timer: Timer;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`timed out waiting for ${what}`)), TIMEOUT_MS);
  });
  return Promise.race([p, late]).finally(() => clearTimeout(timer));
}

class Session {
  lines: Line[] = [];
  stderr = "";
  email: string | undefined;
  // The ones it opened, to delete.
  opened: string[] = [];
  private nextId = 0;
  private pending = new Map<number, (msg: Json) => void>();
  private waiters: { pred: (msg: Json) => boolean; resolve: (msg: Json) => void }[] = [];
  private proc;
  // `undefined` leaves the request unanswered.
  onServerRequest: (msg: Json) => Json | undefined = (msg) => permit("allow_once")(msg);

  constructor(cwd: string, mode: Mode, env: Record<string, string>) {
    // In auto mode it would ask about every call too.
    const plugin = mode === "auto" ? [] : ["--plugin-dir", gate];
    this.proc = spawn([grok, "--no-auto-update", "--permission-mode", mode, "agent", "--no-leader", ...plugin, "stdio"], {
      cwd,
      stdin: "pipe",
      stdout: "pipe",
      stderr: "pipe",
      env: { ...process.env, GROK_HOME: grokHome, USERPROFILE: emptyHome, HOME: emptyHome, ...env },
    });
    this.read();
    (async () => {
      const decoder = new TextDecoder();
      for await (const chunk of this.proc.stderr) this.stderr += decoder.decode(chunk, { stream: true });
    })();
  }

  private async read() {
    const decoder = new TextDecoder();
    let buf = "";
    for await (const chunk of this.proc.stdout) {
      buf += decoder.decode(chunk, { stream: true });
      let nl;
      while ((nl = buf.indexOf("\n")) >= 0) {
        const text = buf.slice(0, nl).replace(/\r$/, "");
        buf = buf.slice(nl + 1);
        if (!text.trim()) continue;
        this.lines.push({ dir: "out", text });
        try {
          this.handle(JSON.parse(text));
        } catch {
          continue;
        }
      }
    }
  }

  private handle(msg: Json) {
    if (msg.id !== undefined && msg.method === undefined) {
      this.pending.get(msg.id)?.(msg);
      this.pending.delete(msg.id);
      return;
    }
    if (msg.id !== undefined) {
      const answer = this.onServerRequest(msg);
      if (answer !== undefined) this.send({ jsonrpc: "2.0", id: msg.id, ...answer });
    }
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

  request(method: string, params: Json): Promise<Json> {
    const id = this.nextId++;
    const reply = new Promise<Json>((resolve) => this.pending.set(id, resolve));
    this.send({ jsonrpc: "2.0", id, method, params });
    return timeout(reply, `${method}'s reply`);
  }

  async ask(method: string, params: Json): Promise<Json> {
    const reply = await this.request(method, params);
    if (reply.error) throw new Error(`${method}: ${JSON.stringify(reply.error)}`);
    return reply.result;
  }

  notify(method: string, params: Json) {
    this.send({ jsonrpc: "2.0", method, params });
  }

  // The first message matching `pred` from now on.
  waitFor(pred: (msg: Json) => boolean, what: string): Promise<Json> {
    return timeout(new Promise((resolve) => this.waiters.push({ pred, resolve })), what);
  }

  async close() {
    this.proc.stdin.end();
    const exited = await Promise.race([this.proc.exited, sleep(3000).then(() => null)]);
    if (exited === null) this.proc.kill();
    await this.proc.exited;
  }
}

const DENIED = "The user denied this.";

const refused = { error: { code: -32601, message: "Method not found" } };

// Answers permission requests with the option of each kind in turn, the last one from then on.
// Rejected with a message Grok goes on with its turn; without one that ends.
function permit(...kinds: string[]) {
  let i = 0;
  return (msg: Json): Json => {
    if (msg.method !== "session/request_permission") return refused;
    const kind = kinds[Math.min(i++, kinds.length - 1)];
    const option = msg.params.options.find((o: Json) => o.kind === kind);
    if (!option) return { result: { outcome: { outcome: "cancelled" } } };
    const _meta = kind === "reject_once" ? { followup_message: DENIED } : undefined;
    return { result: { outcome: { outcome: "selected", optionId: option.optionId }, _meta } };
  };
}

const updateIs = (kind: string) => (msg: Json) => msg.params?.update?.sessionUpdate === kind;
const extension = (name: string) => (msg: Json) => msg.method?.replace(/^_/, "") === `x.ai/${name}`;

async function initialize(s: Session) {
  const result = await s.ask("initialize", {
    protocolVersion: 1,
    clientInfo: { name: "kune", title: "Kune", version: "0.0.0" },
    clientCapabilities: { fs: { readTextFile: false, writeTextFile: false }, terminal: false },
    // Without it Grok's auto mode refuses calls instead of asking.
    _meta: { clientType: "extension" },
  });
  return result.authMethods.some((m: Json) => m.id === "cached_token");
}

async function signIn(s: Session) {
  if (!(await initialize(s))) throw new Error("not signed in: run `grok login`");
  const account = await s.ask("authenticate", { methodId: "cached_token", _meta: { headless: true } });
  s.email = account?._meta?.email;
}

async function configure(s: Session, sessionId: string, opened: Json, model: string) {
  const offered: Json[] = opened.models?.availableModels ?? [];
  const info = offered.find((m) => m.modelId === model);
  if (!info || !IN_PLAN.test(model)) {
    const usable = offered.map((m) => m.modelId).filter((id) => IN_PLAN.test(id));
    throw new Error(`${model} isn't in the plan; these are: ${usable.join(", ")}`);
  }
  const set = (configId: string, value: string) =>
    s.ask("session/set_config_option", { sessionId, configId, value });
  await set("model", model);
  if (info._meta?.supportsReasoningEffort) await set("reasoning_effort", "low");
  if (info._meta?.modelOptions?.some((o: Json) => o.id === "fast")) await set("fast", "false");
}

async function newSession(s: Session, cwd: string, model = MODEL, mcpServers: Json[] = []): Promise<string> {
  const opened = await s.ask("session/new", { cwd, mcpServers });
  s.opened.push(opened.sessionId);
  await configure(s, opened.sessionId, opened, model);
  return opened.sessionId;
}

const prompt = (sessionId: string, text: string, ...more: Json[]) => ({
  sessionId,
  prompt: [{ type: "text", text }, ...more],
});

async function turn(s: Session, sessionId: string, text: string, ...more: Json[]) {
  const reply = await s.request("session/prompt", prompt(sessionId, text, ...more));
  // What Grok still says of the turn after answering.
  await sleep(700);
  return reply;
}

type Open = (name: string, options?: { mode?: Mode; env?: Record<string, string> }) => Promise<Session>;
type Ctx = { cwd: string; open: Open };
// `records` are the fixtures it makes, when that isn't just its own name.
type Scenario = { name: string; records?: string[]; run: (ctx: Ctx) => Promise<void> };

const scenarios: Scenario[] = [
  {
    name: "signed_out",
    async run({ cwd, open }) {
      const home = scratch("grok-home");
      const s = await open("signed_out", { env: { GROK_HOME: home, XAI_API_KEY: "" } });
      if (await initialize(s)) throw new Error("an empty GROK_HOME is signed in");
      const reply = await s.request("session/new", { cwd, mcpServers: [] });
      if (!reply.error) throw new Error("a session opened without an account");
      await s.close();
      remove(home);
    },
  },
  {
    name: "plain",
    records: ["plain", "resume", "resume_gone"],
    async run({ cwd, open }) {
      const first = await open("plain");
      await signIn(first);
      const sessionId = await newSession(first, cwd);
      await turn(first, sessionId, "Reply with exactly: hello");
      await turn(first, sessionId, "Now reply with exactly: bye");
      await first.close();

      const second = await open("resume");
      await signIn(second);
      const resumed = await second.ask("session/resume", { sessionId, cwd, mcpServers: [] });
      await configure(second, sessionId, resumed, MODEL);
      await turn(second, sessionId, "What was the first word you replied with? One word.");

      const third = await open("resume_gone");
      await signIn(third);
      const gone = "01900000-0000-7000-8000-000000000000";
      const reply = await third.request("session/resume", { sessionId: gone, cwd, mcpServers: [] });
      if (!reply.error) throw new Error("resumed a session that doesn't exist");
    },
  },
  {
    name: "tool_call",
    async run({ cwd, open }) {
      const s = await open("tool_call");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      await turn(
        s,
        sessionId,
        "Run `git status --short` and `cat does-not-exist.txt` as two separate commands, read README.md with your file reading tool, create notes.txt containing the line `hi`, change that line to `hello` with your edit tool, then tell me what you did in one sentence.",
      );
    },
  },
  {
    name: "reasoning",
    async run({ cwd, open }) {
      const s = await open("reasoning");
      await signIn(s);
      const sessionId = await newSession(s, cwd, REASONING_MODEL);
      await turn(s, sessionId, "Is 391 prime? Think it through, then run `git status --short`, then answer yes or no.");
    },
  },
  {
    name: "approval",
    async run({ cwd, open }) {
      const s = await open("approval");
      s.onServerRequest = permit("allow_once", "reject_once", "allow_once");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      await turn(s, sessionId, "Run `git tag one` and say done.");
      await turn(s, sessionId, "Run `git tag two`. If you can't, just say so and don't try anything else.");
      await turn(s, sessionId, "Create a file a.txt containing `a`, then say done.");
    },
  },
  {
    name: "auto",
    async run({ cwd, open }) {
      const s = await open("auto", { mode: "auto" });
      s.onServerRequest = permit("reject_once");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      await turn(s, sessionId, "Run `git tag one`, then create a.txt containing `a`, then say done.");
    },
  },
  {
    name: "interrupt",
    async run({ cwd, open }) {
      const s = await open("interrupt");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      let chunks = 0;
      const writing = s.waitFor((m) => updateIs("agent_message_chunk")(m) && ++chunks >= 5, "the story");
      const done = turn(s, sessionId, "Write a 1500 word story about a lighthouse keeper. No tools.");
      await writing;
      s.notify("session/cancel", { sessionId, _meta: { cancelTrigger: "ctrl_c" } });
      await done;
      await turn(s, sessionId, "Reply with exactly: hello");
    },
  },
  {
    name: "interrupt_approval",
    async run({ cwd, open }) {
      const s = await open("interrupt_approval");
      s.onServerRequest = (msg) => (msg.method === "session/request_permission" ? undefined : refused);
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const asked = s.waitFor((m) => m.method === "session/request_permission", "a permission request");
      const done = turn(s, sessionId, "Run `git tag one`.");
      const { id } = await asked;
      s.notify("session/cancel", { sessionId, _meta: { cancelTrigger: "ctrl_c" } });
      s.send({ jsonrpc: "2.0", id, result: { outcome: { outcome: "cancelled" } } });
      await done;
    },
  },
  {
    name: "steer",
    async run({ cwd, open }) {
      const s = await open("steer");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const running = s.waitFor(updateIs("tool_call"), "a command");
      const done = turn(s, sessionId, "Run `sleep 6` in the foreground, then reply with exactly: apple");
      await running;
      await s.ask("_x.ai/interject", { sessionId, interjectionId: "steer-1", text: "Reply with exactly `pear` instead." });
      await done;
    },
  },
  {
    name: "question",
    async run({ cwd, open }) {
      const s = await open("question");
      const other = permit("allow_once");
      s.onServerRequest = (msg) => {
        if (!extension("ask_user_question")(msg)) return other(msg);
        const { questions } = msg.params.params ?? msg.params;
        const answers = Object.fromEntries(questions.map((q: Json) => [q.question, [q.options[0].label]]));
        return { result: { outcome: "accepted", answers } };
      };
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const asked = s.waitFor(extension("ask_user_question"), "a question");
      const done = turn(s, sessionId, "Ask me with your question tool whether I prefer red or blue, then reply with my answer.");
      await Promise.all([asked, done]);
    },
  },
  {
    name: "subagent",
    async run({ cwd, open }) {
      const s = await open("subagent");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      await turn(
        s,
        sessionId,
        "Start one subagent in the foreground that runs `git tag one`, reads README.md and reports its first line. Wait for it, then repeat what it said.",
      );
    },
  },
  {
    name: "subagent_background",
    async run({ cwd, open }) {
      const s = await open("subagent_background");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const ended = s.waitFor(updateIs("subagent_finished"), "the subagent's end");
      await turn(
        s,
        sessionId,
        "Start one subagent in the background that runs `sleep 8` and then says built. Don't wait for it or poll it. Reply with exactly: started",
      );
      await ended;
      // Grok may start a turn by itself now.
      await sleep(6000);
    },
  },
  {
    name: "mcp",
    async run({ cwd, open }) {
      const server = kuneTools();
      const s = await open("mcp");
      await signIn(s);
      const url = `http://127.0.0.1:${server.port}/mcp`;
      const sessionId = await newSession(s, cwd, MODEL, [{ type: "http", name: "kune", url, headers: [] }]);
      await turn(s, sessionId, "Call the tools `whoami` and `fail` of the MCP server `kune`, then reply with the fruit you got.");
      server.stop(true);
    },
  },
  {
    name: "rewind",
    async run({ cwd, open }) {
      const s = await open("rewind");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      await turn(s, sessionId, "The word is mango. Reply with exactly: ok");
      await turn(s, sessionId, "The word is now kiwi. Reply with exactly: ok");
      const { rewind_points } = await s.ask("_x.ai/rewind/points", { sessionId });
      const targetPromptIndex = rewind_points.at(-1).prompt_index;
      await s.ask("_x.ai/rewind/execute", { sessionId, targetPromptIndex, force: true, mode: "conversation_only" });
      await turn(s, sessionId, "What is the word? One word.");
    },
  },
  {
    name: "withdraw",
    async run({ cwd, open }) {
      const s = await open("withdraw");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const running = s.waitFor(updateIs("tool_call"), "a command");
      const done = turn(s, sessionId, "Run `sleep 6` in the foreground, then reply with exactly: apple");
      await running;
      const steer = { sessionId, interjectionId: "steer-1" };
      await s.ask("_x.ai/interject", { ...steer, text: "Reply with exactly `pear` instead." });
      await sleep(1500);
      await s.ask("_x.ai/interject/withdraw", steer);
      await done;
    },
  },
  {
    name: "steer_late",
    async run({ cwd, open }) {
      const s = await open("steer_late");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      let chunks = 0;
      const writing = s.waitFor((m) => updateIs("agent_message_chunk")(m) && ++chunks >= 5, "the story");
      const done = turn(s, sessionId, "Write a 150 word story about a lighthouse keeper. No tools.");
      await writing;
      await s.ask("_x.ai/interject", { sessionId, interjectionId: "steer-1", text: "Now reply with exactly: pear" });
      await done;
      // Grok may answer it in a turn of its own.
      await sleep(8000);
    },
  },
  {
    name: "subagent_stop",
    async run({ cwd, open }) {
      const s = await open("subagent_stop");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const started = s.waitFor(updateIs("subagent_spawned"), "the subagent");
      const ended = s.waitFor(updateIs("subagent_finished"), "the subagent's end");
      await turn(
        s,
        sessionId,
        "Start one subagent in the background that runs `sleep 40` and then says built. Don't wait for it or poll it. Reply with exactly: started",
      );
      const { params } = await started;
      await s.request("_x.ai/subagent/cancel", { sessionId, subagentId: params.update.subagent_id });
      await ended;
      await sleep(6000);
    },
  },
  {
    name: "question_skipped",
    async run({ cwd, open }) {
      const s = await open("question_skipped");
      const other = permit("allow_once");
      s.onServerRequest = (msg) =>
        extension("ask_user_question")(msg) ? { result: { outcome: "cancelled" } } : other(msg);
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const asked = s.waitFor(extension("ask_user_question"), "a question");
      const done = turn(s, sessionId, "Ask me with your question tool whether I prefer red or blue. If I don't say, reply with exactly: green");
      await Promise.all([asked, done]);
    },
  },
  {
    name: "steer_idle",
    async run({ cwd, open }) {
      const s = await open("steer_idle");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      await turn(s, sessionId, "Reply with exactly: apple");
      await s.request("_x.ai/interject", { sessionId, interjectionId: "steer-1", text: "Reply with exactly: pear" });
      await sleep(8000);
    },
  },
  {
    name: "steer_interrupted",
    async run({ cwd, open }) {
      const s = await open("steer_interrupted");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const running = s.waitFor(updateIs("tool_call"), "a command");
      const done = turn(s, sessionId, "Run `sleep 20` in the foreground, then reply with exactly: apple");
      await running;
      await s.ask("_x.ai/interject", { sessionId, interjectionId: "steer-1", text: "Reply with exactly `pear` instead." });
      await sleep(1500);
      s.notify("session/cancel", { sessionId, _meta: { cancelTrigger: "ctrl_c" } });
      await done;
      await sleep(5000);
      await turn(s, sessionId, "Reply with exactly: hello");
    },
  },
  {
    name: "kill",
    async run({ cwd, open }) {
      const s = await open("kill");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const started = s.waitFor(extension("task_backgrounded"), "the command's start");
      await turn(
        s,
        sessionId,
        "Start `sleep 60; echo built` as a background command. Don't wait for it or poll it. Reply with exactly: started",
      );
      const { params } = await started;
      await s.ask("_x.ai/task/kill", { sessionId, taskId: (params.update ?? params).task_id });
      await sleep(6000);
    },
  },
  {
    name: "background",
    async run({ cwd, open }) {
      const s = await open("background");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const ended = s.waitFor(extension("task_completed"), "the command's end");
      await turn(
        s,
        sessionId,
        "Start `sleep 12; echo built` as a background command. Don't wait for it or poll it. Reply with exactly: started",
      );
      await ended;
      // Grok may start a turn by itself now.
      await sleep(6000);
    },
  },
  {
    name: "image",
    async run({ cwd, open }) {
      const s = await open("image");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      const image = { type: "image", mimeType: "image/png", data: RED_PNG.toString("base64") };
      await turn(s, sessionId, "What color is this image? One word.", image);
    },
  },
  {
    name: "compact",
    async run({ cwd, open }) {
      const s = await open("compact");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      await turn(s, sessionId, "Reply with exactly: ok");
      await turn(s, sessionId, "/compact");
      // What's left is only counted now.
      await turn(s, sessionId, "Reply with exactly: again");
    },
  },
  {
    name: "error",
    async run({ cwd, open }) {
      const s = await open("error");
      await signIn(s);
      const sessionId = await newSession(s, cwd);
      await s.request("session/set_config_option", { sessionId, configId: "model", value: "no-such-model-kune" });
      await s.request("session/prompt", prompt("01900000-0000-7000-8000-000000000000", "hello"));
    },
  },
];

const fixtures = (scenario: Scenario) => scenario.records ?? [scenario.name];

// A 64×64 red PNG.
const RED_PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAAS0lEQVR42u3PQQkAAAgAsetfWiP4FgYrsKZeS0BAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEDgsqnc8OJg6Ln3AAAAAElFTkSuQmCC",
  "base64",
);

// Stands in for Kune's MCP server.
function kuneTools() {
  const tool = (name: string, description: string) => ({ name, description, inputSchema: { type: "object", properties: {} } });
  return Bun.serve({
    port: 0,
    async fetch(request) {
      if (request.method !== "POST") return new Response(null, { status: 405 });
      const { id, method, params } = (await request.json()) as Json;
      const answer = (result: Json) => Response.json({ jsonrpc: "2.0", id, result });
      switch (method) {
        case "initialize":
          return answer({
            protocolVersion: params.protocolVersion,
            capabilities: { tools: {} },
            serverInfo: { name: "kune", version: "0.0.0" },
          });
        case "tools/list":
          return answer({ tools: [tool("whoami", "Says which fruit you are"), tool("fail", "Always fails")] });
        case "tools/call":
          return params.name === "fail"
            ? answer({ isError: true, content: [{ type: "text", text: "It failed, as it should." }] })
            : answer({ content: [{ type: "text", text: "You are a banana." }] });
        default:
          return new Response(null, { status: 202 });
      }
    },
  });
}

function makeRepo(): string {
  const dir = scratch("grok");
  writeFileSync(join(dir, "README.md"), "# demo\n");
  const git = (...a: string[]) => Bun.spawnSync(["git", ...a], { cwd: dir });
  git("init", "-q", "-b", "main");
  git("-c", "user.name=Kune", "-c", "user.email=kune@example.com", "add", ".");
  git("-c", "user.name=Kune", "-c", "user.email=kune@example.com", "commit", "-q", "-m", "Initial commit");
  return dir;
}

const COMMANDS = ["compact", "always-approve", "context", "session-info", "feedback", "goal"];
// The user's own setup and news, nothing a session needs.
const DROPPED = ["x.ai/settings/update", "x.ai/announcements/update", "x.ai/mcp/", "x.ai/fs/", "x.ai/fs_notify"];
// Dozens of them, each with its levels. One stays, as an example.
const OTHER_MODEL = /^(claude|gpt|gemini|muse|kimi|glm|aws|deepseek)-(?!haiku-5-5$)/;
const IDENTIFYING = /^(email|agentId|agentInstanceId|hostname|teamId|userId|principalId|(team|user|principal|organization)_(id|name))$/;

const dashed = (path: string) => path.replace(/[^A-Za-z0-9]+/g, "-").replace(/^-/, "");

function anonymous(value: Json, key = ""): Json {
  if (typeof value === "string" && value && IDENTIFYING.test(key)) return key === "email" ? "me@example.com" : "scrubbed";
  if (Array.isArray(value)) {
    if (key === "mcpServers") return [];
    if (key === "availableCommands") value = value.filter((c: Json) => COMMANDS.includes(c.name));
    value = value.filter((v: Json) => !OTHER_MODEL.test(v?.modelId ?? v?.value ?? v?.id ?? ""));
    return value.map((v: Json) => anonymous(v));
  }
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, anonymous(v, k)]));
}

function scrubber(cwd: string, email: string | undefined): (line: string) => string | undefined {
  const win = process.platform === "win32";
  const repo = win ? "C:\\repo" : "/tmp/repo";
  const home = win ? "C:\\Users\\me" : "/Users/me";
  const pairs: [string, string][] = [];
  const add = (from: string | undefined, to: string) => {
    if (!from) return;
    // As a path, with `/`, and as either looks inside JSON, once or twice.
    for (const [f, t] of [[from, to], [from.replaceAll("\\", "/"), to.replaceAll("\\", "/")]]) {
      const once = [JSON.stringify(f).slice(1, -1), JSON.stringify(t).slice(1, -1)];
      const twice = once.map((s) => JSON.stringify(s).slice(1, -1));
      pairs.push([f, t], [once[0], once[1]], [twice[0], twice[1]]);
    }
    // As Grok names its folders for it.
    pairs.push([encodeURIComponent(from), encodeURIComponent(to)]);
    if (/[\\/]/.test(from)) pairs.push([dashed(from), dashed(to)]);
  };
  add(cwd, repo);
  const top = Bun.spawnSync(["git", "rev-parse", "--show-toplevel"], { cwd }).stdout.toString().trim();
  add(win ? top.replaceAll("/", "\\") : top, repo);
  add(gate, win ? "C:\\gate" : "/tmp/gate");
  add(emptyHome, home);
  add(homedir(), home);
  add(hostname(), "kune-host");
  add(email, "me@example.com");
  pairs.sort((a, b) => b[0].length - a[0].length);
  const user = homedir().split(/[\\/]/).pop()!;
  return (line) => {
    let msg: Json;
    try {
      msg = JSON.parse(line);
    } catch {
      return undefined;
    }
    const method = msg.method?.replace(/^_/, "");
    if (msg.id === undefined && method && DROPPED.some((d) => method.startsWith(d))) return undefined;
    let out = JSON.stringify(anonymous(msg));
    for (const [from, to] of pairs) out = out.replaceAll(from, to);
    const left = [user.length > 3 && user, hostname(), email].filter((s) => s && out.toLowerCase().includes(s.toLowerCase()));
    if (left.length) throw new Error(`a line still has personal details: ${out.slice(0, 200)}`);
    return out;
  };
}

async function record(scenario: Scenario, wanted: string[]): Promise<boolean> {
  const cwd = makeRepo();
  const sessions = new Map<string, Session>();
  let failed: unknown;
  try {
    await scenario.run({
      cwd,
      async open(name, { mode = "default", env = {} } = {}) {
        const s = new Session(cwd, mode, env);
        sessions.set(name, s);
        return s;
      },
    });
  } catch (err) {
    failed = err;
  }
  await Promise.all([...sessions.values()].map((s) => s.close()));

  const report: string[] = [];
  for (const [name, s] of sessions) {
    if (!wanted.includes(name)) continue;
    try {
      const scrub = scrubber(cwd, s.email);
      const only = (dir: Line["dir"]) =>
        s.lines.filter((l) => l.dir === dir).flatMap((l) => scrub(l.text) ?? []);
      const [out, written] = [only("out"), only("in")];
      if (failed) continue;
      writeFileSync(join(outDir, `${name}.jsonl`), out.join("\n") + "\n");
      writeFileSync(join(outDir, `${name}.stdin.jsonl`), written.join("\n") + "\n");
      report.push(`${name}: ${out.length} lines`);
    } catch (err) {
      failed ??= err;
    }
  }
  if (failed) {
    // Not scrubbed, so it stays out of the repository.
    const log = join(tmpdir(), `kune-grok-${scenario.name}.log`);
    const all = [...sessions].map(([name, s]) => [`== ${name}`, ...s.lines.map((l) => `${l.dir} ${l.text}`), s.stderr].join("\n"));
    writeFileSync(log, all.join("\n"));
    report.push(`${scenario.name} failed: ${failed} (log: ${log})`);
  }
  console.log(report.join("\n"));
  for (const id of [...sessions.values()].flatMap((s) => s.opened)) {
    await spawn([grok, "--no-auto-update", "sessions", "delete", id], { cwd, stdout: "ignore", stderr: "ignore" }).exited;
  }
  // Its folders for the repository, which deleting the sessions leaves.
  remove(join(grokHome, "sessions", encodeURIComponent(cwd)));
  remove(join(grokHome, "agent-host/projects", dashed(cwd)));
  remove(cwd);
  return !failed;
}

async function main() {
  const all = scenarios.flatMap(fixtures);
  const wanted = args.length ? args : all;
  const unknown = wanted.filter((w) => !all.includes(w));
  if (unknown.length) throw new Error(`unknown scenarios: ${unknown.join(", ")}`);
  mkdirSync(outDir, { recursive: true });
  writeGate();

  const queue = scenarios.filter((s) => fixtures(s).some((f) => wanted.includes(f)));
  let ok = true;
  const work = async () => {
    for (let next; (next = queue.shift()); ) ok = (await record(next, wanted)) && ok;
  };
  await Promise.all(Array.from({ length: AT_ONCE }, work));
  remove(gate);
  remove(emptyHome);
  process.exit(ok ? 0 : 1);
}

await main();
