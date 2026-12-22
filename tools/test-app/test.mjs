// Uses the real window like a person would, against a small SSH server on this
// computer. Windows only, because it steers the page through WebView2.
// docs/plan.md says how to build what it needs.
//
// It keeps its hosts, pictures and browser data in target/test-app/run.

import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const folder = resolve(process.argv[2] ?? "target/test-app");
const run = join(folder, "run", new Date().toISOString().replaceAll(":", "-"));
const debugPort = 9333;
mkdirSync(run, { recursive: true });

const programs = [];
let failed = 0;
let port;

function start(name, args, env) {
  const program = spawn(join(folder, "debug", `${name}.exe`), args, {
    env: { ...process.env, ...env },
    stdio: ["ignore", "pipe", "inherit"],
  });
  programs.push(program);
  return program;
}

async function startServer(port, password, shells = "all") {
  const program = start("harborterm-test-ssh-server", [String(port)], {
    HARBORTERM_SSH_PASSWORD: password,
    HARBORTERM_SSH_SHELLS: shells,
  });
  let output = "";
  for await (const part of program.stdout) {
    output += part;
    const [fingerprint, actual, rest] = output.split(/\r?\n/);
    if (rest !== undefined) return { program, fingerprint, port: Number(actual) };
  }
  throw new Error("the SSH server did not start");
}

async function stop({ program }) {
  const over = new Promise((done) => program.once("exit", done));
  program.kill();
  await over;
}

const terminalRows = `(document.querySelector(".tab.visible .pane.active .xterm-rows")?.children ?? [])`;
const terminalText = `[...${terminalRows}]
  .map((row) => row.textContent.replaceAll("\\u00a0", " ").trimEnd()).join("\\n").trimEnd()`;

/** Speaks the protocol of the browser tools. */
class Page {
  static async open() {
    start("harborterm-desktop", [], {
      HARBORTERM_DATA: run,
      WEBVIEW2_USER_DATA_FOLDER: join(folder, "run", "browser"),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: [
        `--remote-debugging-port=${debugPort}`,
        "--disable-features=CalculateNativeWinOcclusion",
      ].join(" "),
    });
    for (let tries = 0; tries < 100; tries++) {
      try {
        const list = await (await fetch(`http://127.0.0.1:${debugPort}/json`)).json();
        const target = list.find(({ type, url }) => type === "page" && url.includes("tauri"));
        if (target) return await new Page().connect(target.webSocketDebuggerUrl);
      } catch {
        // It is still starting.
      }
      await sleep(200);
    }
    throw new Error("the window did not open");
  }

  async connect(url) {
    this.waiting = new Map();
    this.problems = [];
    this.last = 0;
    this.socket = new WebSocket(url);
    this.socket.onmessage = ({ data }) => {
      const message = JSON.parse(data);
      if (message.id) {
        this.waiting.get(message.id)(message);
        this.waiting.delete(message.id);
      } else if (message.method === "Runtime.exceptionThrown") {
        this.problems.push(message.params.exceptionDetails.exception?.description);
      } else if (message.method === "Log.entryAdded" && message.params.entry.level === "error") {
        this.problems.push(message.params.entry.text);
      }
    };
    await new Promise((done, fail) => {
      this.socket.onopen = done;
      this.socket.onerror = fail;
    });
    await this.send("Runtime.enable");
    await this.send("Log.enable");
    await this.send("Emulation.setFocusEmulationEnabled", { enabled: true });
    return this;
  }

  async send(method, params = {}) {
    const id = ++this.last;
    const answer = new Promise((done) => this.waiting.set(id, done));
    this.socket.send(JSON.stringify({ id, method, params }));
    const { result, error } = await answer;
    if (error) throw new Error(`${method}: ${error.message}`);
    return result;
  }

  async read(expression) {
    const { result, exceptionDetails } = await this.send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
    });
    if (exceptionDetails) throw new Error(exceptionDetails.exception?.description);
    return result.value;
  }

  async until(what, expression, seconds = 10) {
    const end = Date.now() + seconds * 1000;
    while (Date.now() < end) {
      if (await this.read(expression)) return;
      await sleep(50);
    }
    throw new Error(`never happened: ${what}\n${await this.read("document.body.innerText")}`);
  }

  sees(text, seconds) {
    return this.until(text, `document.body.innerText.includes(${JSON.stringify(text)})`, seconds);
  }

  /** What the terminal in use shows. */
  shows(text, seconds) {
    return this.until(text, `${terminalText}.includes(${JSON.stringify(text)})`, seconds);
  }

  type(text) {
    return this.send("Input.insertText", { text });
  }

  async press(key, { ctrl = false, shift = false } = {}) {
    const codes = { Enter: 13, Tab: 9, Escape: 27, ArrowLeft: 37, ArrowRight: 39 };
    const letter = key.length === 1;
    const event = {
      key: letter && shift ? key.toUpperCase() : key,
      code: letter ? `Key${key.toUpperCase()}` : key,
      windowsVirtualKeyCode: codes[key] ?? key.toUpperCase().charCodeAt(0),
      modifiers: (ctrl ? 2 : 0) + (shift ? 8 : 0),
      text: key === "Enter" ? "\r" : letter && !ctrl ? key : undefined,
    };
    await this.send("Input.dispatchKeyEvent", { type: "keyDown", ...event });
    await this.send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
  }

  async line(text) {
    await this.type(text);
    await this.press("Enter");
  }

  /** Clicks the middle, so that something in front of it is noticed. */
  async click(name, within = "body") {
    const places = ["button", "label", "summary"].map((tag) => `${within} ${tag}`).join();
    const target = `[...document.querySelectorAll(${JSON.stringify(places)})].find((one) =>
      one.checkVisibility() &&
      (one.ariaLabel ?? one.innerText).trim().startsWith(${JSON.stringify(name)}))`;
    await this.until(`button ${name}`, `Boolean(${target})`);
    const { x, y } = await this.read(`(() => {
      const target = ${target};
      target.scrollIntoView({ block: "nearest" });
      const { left, top, width, height } = target.getBoundingClientRect();
      return { x: left + width / 2, y: top + height / 2 };
    })()`);
    for (const type of ["mousePressed", "mouseReleased"]) {
      const button = { button: "left", buttons: 1, clickCount: 1 };
      await this.send("Input.dispatchMouseEvent", { type, x, y, ...button });
    }
  }

  /** Puts a text in place of the one in a field of the open form. */
  async fill(field, text) {
    const form = `(document.querySelector("dialog[open]") ?? document)`;
    await this.read(`${form}.querySelector("input[id$='-${field}']").select()`);
    await this.type(text);
  }

  async picture(name) {
    const { data } = await this.send("Page.captureScreenshot");
    writeFileSync(join(run, `${name}.png`), Buffer.from(data, "base64"));
  }
}

async function check(name, act) {
  const begin = Date.now();
  try {
    await act();
    console.log(`ok    ${name} (${Date.now() - begin} ms)`);
  } catch (error) {
    failed++;
    console.log(`FAIL  ${name}\n${error.message}`);
  }
}

try {
  let server = await startServer(0, "right");
  port = server.port;
  const page = await Page.open();
  const panes = (count) =>
    page.until(
      `${count} panes`,
      `document.querySelectorAll(".tab.visible .pane").length === ${count}`,
    );
  const noQuestion = async () => {
    if (await page.read(`Boolean(document.querySelector(".tab.visible .cover"))`))
      throw new Error("it asks again");
  };
  const openFirstHost = async () => {
    await page.until("a saved host", `Boolean(document.querySelector("aside .host"))`);
    await page.read(`document.querySelector("aside .host").click()`);
  };
  const tabIs = (name) =>
    page.until(
      `tab ${name}`,
      `document.querySelector("header .tab.current .title")?.innerText === "${name}"`,
    );
  const firstHostIs = (name) =>
    page.until(name, `document.querySelector("aside .name")?.innerText === "${name}"`);

  const openTab = async (server) => {
    await page.press("t", { ctrl: true, shift: true });
    await page.sees("Connect to a host");
    await page.line(`tester@127.0.0.1:${server.port}`);
    await page.sees(server.fingerprint);
    await page.click("Trust this host");
    await page.sees("Sign in to 127.0.0.1");
    await page.line("right");
  };

  await check("a new host shows its key and asks for the password", async () => {
    await page.sees("Connect to a host");
    await page.until("a ready field", `document.activeElement.placeholder === "user@host"`);
    await page.type(`tester@127.0.0.1:${port}`);
    await page.sees("Connects directly");
    await page.picture("1-new-tab");
    await page.press("Enter");
    await page.sees(server.fingerprint);
    await page.picture("2-new-host");
    // This one was meant for the terminal.
    await page.press("Enter");
    await sleep(300);
    await page.sees(server.fingerprint);
    await page.click("Trust this host");
    await page.sees("Sign in to 127.0.0.1");
    await page.line("wrong");
    await page.sees("did not accept that");
    await page.type("right");
    await page.click("Remember it");
    await page.picture("3-password");
    await page.click("Continue");
    await page.shows("Welcome to the test host");
  });

  await check("the host knows the size of the terminal", async () => {
    await page.line("size");
    const footer = await page.read(`document.querySelector("footer").innerText`);
    const [, columns, rows] = footer.match(/(\d+) × (\d+)/);
    await page.shows(`${columns} x ${rows}`);
  });

  await check("fast keys stay in order", async () => {
    const text = "abcdefghijklmnopqrstuvwxyz".repeat(2);
    for (const key of text) await page.press(key);
    await page.shows(text);
    await page.press("c", { ctrl: true });
    await page.shows("^C");
  });

  await check("splits share the sign-in", async () => {
    await page.click("Split right");
    await panes(2);
    await page.shows("Welcome to the test host");
    await noQuestion();
    await page.press("e", { ctrl: true, shift: true });
    await panes(3);
    await page.shows("Welcome to the test host");
    await page.line("hostname");
    await page.shows("internal-test-host");
    await page.picture("4-splits");
    // The smallest window that we allow.
    await page.send("Emulation.setDeviceMetricsOverride", {
      width: 640,
      height: 420,
      deviceScaleFactor: 0,
      mobile: false,
    });
    const isWhole = `document.documentElement.scrollWidth <= 640 &&
      [...document.querySelectorAll(".tab.visible .pane, .toolbar button, footer")]
        .every((one) => one.getBoundingClientRect().right <= 640)`;
    await page.until("everything fits", isWhole);
    await page.picture("4-splits-small");
    await page.send("Emulation.clearDeviceMetricsOverride");
    await page.press("w", { ctrl: true, shift: true });
    await panes(2);
    await page.press("ArrowLeft", { ctrl: true, shift: true });
    await page.shows("^C");
  });

  await check("a long output comes through and can be searched", async () => {
    await page.line("count 100000");
    await page.shows("line 100000", 30);
    await page.press("f", { ctrl: true, shift: true });
    await page.until("the search field", `document.activeElement.placeholder === "Find"`);
    await page.type("line 95123");
    await page.shows("line 95123");
    await page.sees("1 of 1");
    await page.picture("5-search");
    await page.press("Escape");
  });

  await check("a second tab keeps the first one running", async () => {
    await page.press("t", { ctrl: true, shift: true });
    await page.sees("Connect to a host");
    await page.line(`tester@127.0.0.1:${port}`);
    await page.shows("Welcome to the test host");
    await noQuestion();
    await page.line("exit 3");
    await page.sees("ended with code 3");
    await page.press("Enter");
    await page.sees("Connected for");
    await page.press("Tab", { ctrl: true });
    await panes(2);
    await page.press("Tab", { ctrl: true });
    await panes(1);
    await page.click("Close 127.0.0.1", ".tab.current");
    await panes(2);
  });

  await check("opening again starts with an empty terminal and a new sign-in", async () => {
    const gateway = await startServer(0, "right", "first");
    await openTab(gateway);
    await page.shows("Welcome to the test host");
    await page.line("hostname");
    await page.shows("internal-test-host");
    await page.line("exit 1");
    await page.sees("ended with code 1");
    await page.click("Open again");
    const start = JSON.stringify("Welcome to the test host\n$");
    await page.until("only the new text", `${terminalText} === ${start}`);
    await noQuestion();
    await page.line("hostname");
    await page.shows("internal-test-host");
    await page.click("Close 127.0.0.1", ".tab.current");
    await stop(gateway);
  });

  await check("a host that ends every session gets the blame", async () => {
    const gateway = await startServer(0, "right", "none");
    await openTab(gateway);
    await page.sees("The host ended the session before you typed anything (code 1)");
    await page.shows("Your access has run out");
    await page.picture("6-refused");
    await page.click("Close 127.0.0.1", ".tab.current");
    await stop(gateway);
    await panes(2);
  });

  await check("a lost connection comes back, but not to a stranger", async () => {
    await stop(server);
    await page.sees("The connection got lost");
    await page.picture("7-lost");
    server = await startServer(port, "right");
    await page.sees("has changed", 40);
    await page.sees(server.fingerprint);
    await page.picture("8-changed-key");
    const isOff = `[...document.querySelectorAll("button")]
      .find((one) => one.innerText === "Replace the old key").disabled`;
    if (!(await page.read(isOff))) throw new Error("one click is enough to accept the key");
    await page.click("I know why");
    await page.click("Replace the old key");
    const troubles = `document.querySelectorAll(".tab.visible .status, .tab.visible .cover")`;
    await page.until("both panes are back", `${troubles}.length === 0`, 40);
    // Either pane can be the one that has asked.
    await page.press("ArrowLeft", { ctrl: true, shift: true });
    await page.until(
      "the keyboard in the left pane",
      `document.querySelector(".tab.visible .pane").contains(document.activeElement)`,
    );
    // The search has left this pane further up. A key press goes to the end.
    await page.line("hostname");
    await page.until(
      "the new text below the old one",
      `/line 100000\\n\\$[^]*\\nWelcome to the test host\\n\\$ hostname\\n/.test(${terminalText})`,
    );
  });

  await check("a host can be saved, opened and changed", async () => {
    await page.click("Add a host");
    await page.sees("This is all that you have to fill in");
    await page.type(`ssh -p ${port} tester@127.0.0.1`);
    await page.sees("Connects directly");
    await page.fill("name", "test host");
    await page.fill("group", "Tests");
    await page.click("More options", "dialog");
    await page.picture("9-add-a-host");
    await page.click("Save and open", "dialog");
    await tabIs("test host");
    await page.shows("Welcome to the test host");
    await noQuestion();
    await page.click("Hosts", "nav");
    await openFirstHost();
    // This moves the buttons down.
    await page.sees("Connects directly");
    await page.fill("name", "web-01");
    await page.click("Save");
    await firstHostIs("web-01");
    await page.picture("10-hosts");
  });

  await check("a page that loads again keeps the hosts", async () => {
    await page.send("Page.reload");
    await page.until("a new page", `!document.querySelector(".tab") && Boolean(document.querySelector("aside"))`);
    await firstHostIs("web-01");
    await page.sees("Connect to a host");
  });

  await check("a saved password is used, and forgotten on request", async () => {
    await openFirstHost();
    await tabIs("web-01");
    await page.shows("Welcome to the test host");
    await noQuestion();
    await page.click("Close web-01", ".tab.current");
    await stop(server);
    server = await startServer(port, "new");
    await openFirstHost();
    await page.click("I know why");
    await page.click("Replace the old key");
    await page.sees("did not accept that");
    await page.type("new");
    await page.click("Remember it");
    await page.click("Continue");
    await page.shows("Welcome to the test host");
    await sleep(300);
    await page.click("Close web-01", ".tab.current");
    await openFirstHost();
    await page.sees("Sign in to 127.0.0.1");
    await page.press("Escape");
    await page.sees("cancelled");
  });

  await check("a host can be deleted", async () => {
    await page.click("Hosts", "nav");
    await openFirstHost();
    // This moves the buttons down.
    await page.sees("Connects directly");
    await page.click("Delete");
    await page.click("Yes, delete web-01");
    await page.sees("No saved hosts");
  });

  await check("the page has no errors", () => {
    if (page.problems.length > 0) throw new Error(page.problems.join("\n"));
  });
} catch (error) {
  failed++;
  console.log(error);
} finally {
  for (const program of programs) program.kill();
  // The test forgets its password by itself, but not when it stops half way.
  spawnSync("cmdkey", [`/delete:LegacyGeneric:target=tester@127.0.0.1:${port}.HarborTerm`]);
}
console.log(failed ? `${failed} failed` : "all passed", `\npictures: ${run}`);
process.exit(failed ? 1 : 0);
