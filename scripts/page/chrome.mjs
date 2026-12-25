// Drives a Chrome that is installed, over its own protocol. Nothing to install: Node 22 or newer has all it takes.

import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const PLACES = [
  process.env.CHROME,
  "/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser",
  "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Chromium.app/Contents/MacOS/Chromium",
];

export const pause = (ms) => new Promise((done) => setTimeout(done, ms));

/** One tab of a fresh Chrome, which can open more with `tab`. */
export async function chrome({ dark = false } = {}) {
  const program = PLACES.find((path) => path && existsSync(path));
  if (!program) throw new Error("no Chrome was found; set CHROME to its program");
  const folder = mkdtempSync(join(tmpdir(), "fabula-chrome-"));
  const child = spawn(program, [
    "--headless=new", "--remote-debugging-port=0", `--user-data-dir=${folder}`, "--no-first-run", "--no-default-browser-check",
    "--disable-gpu", "--lang=en-GB", ...(process.env.CI ? ["--no-sandbox"] : []), "about:blank",
  ], { stdio: ["ignore", "ignore", "pipe"], env: { ...process.env, LANGUAGE: "en_GB", TZ: "UTC" } });
  const address = await new Promise((found, failed) => {
    let said = "";
    child.stderr.on("data", (some) => {
      said += some;
      const hit = said.match(/DevTools listening on (ws:\S+)/);
      if (hit) found(hit[1]);
    });
    child.on("exit", () => failed(new Error(`Chrome ended: ${said.slice(-500)}`)));
  });
  const socket = new WebSocket(address);
  await new Promise((open, failed) => socket.addEventListener("open", open) || socket.addEventListener("error", failed));

  let last = 0;
  const waiting = new Map();
  const tabs = new Map();
  socket.addEventListener("message", ({ data }) => {
    const { id, result, error, method, params, sessionId } = JSON.parse(data);
    if (id) {
      const [done, failed] = waiting.get(id);
      waiting.delete(id);
      return error ? failed(new Error(error.message)) : done(result);
    }
    tabs.get(sessionId)?.(method, params);
  });
  const call = (sessionId, method, params = {}) => new Promise((done, failed) => {
    last += 1;
    waiting.set(last, [done, failed]);
    socket.send(JSON.stringify({ id: last, method, params, sessionId }));
  });
  const close = async () => {
    const ended = new Promise((done) => child.on("exit", done));
    socket.close();
    child.kill();
    await ended;
    rmSync(folder, { recursive: true, force: true, maxRetries: 5 });
  };
  const open = () => tab(call, tabs, dark);
  return { ...(await open()), tab: open, close };
}

/** One tab: what it does wrong, what it asks for, and what a person can do in it. */
async function tab(call, tabs, dark) {
  const wrong = [];
  const asked = [];
  const { targetId } = await call(undefined, "Target.createTarget", { url: "about:blank" });
  const { sessionId } = await call(undefined, "Target.attachToTarget", { targetId, flatten: true });
  const send = (method, params) => call(sessionId, method, params);
  tabs.set(sessionId, (method, params) => {
    if (method === "Runtime.exceptionThrown") wrong.push(params.exceptionDetails.exception?.description ?? params.exceptionDetails.text);
    if (method === "Runtime.consoleAPICalled" && params.type === "error") wrong.push(params.args.map((one) => one.value).join(" "));
    if (method === "Log.entryAdded" && params.entry.level === "error" && !/status of 40[01]/.test(params.entry.text)) wrong.push(params.entry.text);
    if (method === "Page.javascriptDialogOpening") wrong.push(`a dialog: ${params.message}`);
    if (method === "Network.requestWillBeSent") asked.push({ url: params.request.url, body: params.request.postData ?? "" });
  });
  for (const part of ["Page", "Runtime", "Network", "Log"]) await send(`${part}.enable`);
  const size = (width, height = 900) => send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 2, mobile: width < 500 });
  await size(1100);
  await send("Emulation.setLocaleOverride", { locale: "en-GB" });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: dark ? "dark" : "light" }] });

  const page = {
    wrong,
    asked,
    size,
    /** What an expression gives in the page. */
    async get(expression) {
      const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
      if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
      return result.value;
    },
    async until(expression, what = expression, seconds = 20) {
      for (const end = Date.now() + seconds * 1000; Date.now() < end; await pause(50)) if (await page.get(`Boolean(${expression})`)) return;
      throw new Error(`waited ${seconds} seconds for: ${what}. The page says: ${(await page.get("document.body.innerText")).slice(0, 600)}`);
    },
    /** Until nothing on the page waits for an answer any more. */
    settled: async () => {
      await pause(60);
      await page.until("!document.querySelector('[aria-busy], .wait')", "all answers");
      await pause(60);
    },
    async open(url) {
      await send("Page.navigate", { url });
      await page.until("document.readyState === 'complete'");
      await page.settled();
    },
    async back() {
      await page.get("history.back()");
      await page.settled();
    },
    /** Types into a field as a person does, and presses Enter. */
    async enter(selector, text) {
      await page.get(`(() => { const one = document.querySelector(${JSON.stringify(selector)}); one.focus(); one.select(); })()`);
      await send("Input.insertText", { text });
      for (const type of ["keyDown", "keyUp"]) await send("Input.dispatchKeyEvent", { type, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: type === "keyDown" ? "\r" : undefined });
      await page.settled();
    },
    /** Clicks the first element with this text, where a person would. */
    async click(text, selector = "a, button, summary") {
      const spot = await page.get(`(() => {
        const one = [...document.querySelectorAll(${JSON.stringify(selector)})].find((one) => one.innerText?.trim().startsWith(${JSON.stringify(text)}) && one.checkVisibility());
        if (!one) return null;
        one.scrollIntoView({ block: "center" });
        const { x, y, width, height } = one.getClientRects()[0];
        return { x: x + Math.min(width / 2, 20), y: y + height / 2 };
      })()`);
      if (!spot) throw new Error(`nothing to click says "${text}". The page says: ${(await page.get("document.body.innerText")).slice(0, 600)}`);
      for (const type of ["mousePressed", "mouseReleased"]) await send("Input.dispatchMouseEvent", { type, ...spot, button: "left", clickCount: 1 });
      await page.settled();
    },
    text: (selector = "#shown") => page.get(`document.querySelector(${JSON.stringify(selector)})?.innerText ?? ""`),
    async picture(path, height = null) {
      const { data } = await send("Page.captureScreenshot", { format: "png", captureBeyondViewport: true, clip: { x: 0, y: 0, scale: 1, ...(await page.get("({ width: innerWidth, height: Math.max(innerHeight, document.body.scrollHeight) })")), ...(height && { height }) } });
      writeFileSync(path, Buffer.from(data, "base64"));
    },
  };
  return page;
}
