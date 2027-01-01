// The page as a person meets it: Fabula with a made-up company, in a real Chrome.
//   cargo build -p fabula-cli && node --test scripts/page/test.mjs
// PICTURES=folder keeps a picture of each step.

import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { after, before, test } from "node:test";
import { promisify } from "node:util";
import { chrome, pause } from "./chrome.mjs";
import { accounts, company, standIn } from "./company.mjs";

const repository = resolve(import.meta.dirname, "../..");
const program = resolve(repository, process.env.FABULA ?? "target/debug/fabula");
const folder = join(mkdtempSync(join(tmpdir(), "fabula-page-")), "acme");
const pictures = process.env.PICTURES;
let base, keys, model, fabula, page;

const free = () => new Promise((done) => {
  const server = createServer().listen(0, "127.0.0.1", () => {
    const { port } = server.address();
    server.close(() => done(port));
  });
});
const run = async (...words) => (await promisify(execFile)(program, words, { cwd: folder, timeout: 120_000 })).stdout;
const picture = async (name) => pictures && page.picture(join(pictures, `${name}.png`));
const has = async (...words) => {
  const text = await page.text();
  for (const word of words) assert.ok(text.includes(word), `"${word}" is not on the page:\n${text.slice(0, 1500)}`);
};
const lacks = async (...words) => {
  const text = await page.text();
  for (const word of words) assert.ok(!text.includes(word), `"${word}" is on the page:\n${text.slice(0, 1500)}`);
};
/** The examples are of 2026, and a day of another year than this is shown with it. */
const in2026 = (day) => (new Date().getUTCFullYear() === 2026 ? day : `${day} 2026`);
const asked = (tool) => page.asked.filter((one) => one.url.endsWith(`/tools/${tool}`)).length;
const inSight = (selector) => page.get(`(() => { const r = document.querySelector(${JSON.stringify(selector)})?.getBoundingClientRect(); return !!r && r.top > 0 && r.bottom < innerHeight; })()`);

before(async () => {
  if (pictures) mkdirSync(pictures, { recursive: true });
  model = await standIn();
  const port = await free();
  base = `http://127.0.0.1:${port}`;
  company(repository, folder, port, model.url);
  await run("collect");
  keys = {};
  for (const name of ["ann", "ben"]) keys[name] = (await run("key", "add", name)).match(/fab_\w+/)[0];
  fabula = spawn(program, ["run", "--only-serve"], { cwd: folder, stdio: "ignore" });
  await answers(base);
  page = await chrome({ dark: Boolean(process.env.DARK) });
});

after(async () => {
  await page?.close();
  fabula?.kill();
  model?.close();
  rmSync(join(folder, ".."), { recursive: true, force: true });
});

async function answers(address) {
  for (let tries = 0; tries < 100 && !(await fetch(`${address}/health`).catch(() => null)); tries += 1) await pause(100);
}

const signIn = async (name) => {
  await page.open(`${base}/`);
  if (await page.get("!document.querySelector('#leave').hidden")) await page.click("Sign out");
  await page.enter("#key", keys[name]);
};

test("a key that is wrong is told, and one that is right opens the company", async () => {
  await page.open(`${base}/`);
  await picture("key");
  await page.enter("#key", "fab_wrong");
  await has("opens nothing");
  await page.enter("#key", keys.ben);
  assert.match(await page.text("#bar"), /Acme Telescopes\s+Companies\s+ben/);
});

test("the start shows whom one talks with, the last talk first", async () => {
  await signIn("ben");
  await has("Companies you talk with", "Northwind Observatory", "Lakeside School", "next ", "last read");
  await lacks("Harbour Capital", "Harbour Optics", "They talked with us");
  const first = await page.text(".rows li");
  assert.match(first, /^Northwind Observatory/);
  await picture("start");
});

test("whoever has only notes yet starts with those", async () => {
  const [home, port] = [join(folder, "../first"), await free()];
  mkdirSync(home);
  const first = (...words) => promisify(execFile)(program, words, { cwd: home, timeout: 60_000 });
  await first("init", "Tiny", "eve@tiny.example");
  writeFileSync(join(home, "notes/pricing.md"), "# Pricing\n\nWe charge 40 euros a month.\n");
  writeFileSync(join(home, "fabula.toml"), `${readFileSync(join(home, "fabula.toml"))}\n[server]\nlisten = "127.0.0.1:${port}"\n`);
  await first("check");
  await first("collect");
  const key = (await first("key", "add", "eve")).stdout.match(/fab_\w+/)[0];
  const server = spawn(program, ["run", "--only-serve"], { cwd: home, stdio: "ignore" });
  try {
    await answers(`http://127.0.0.1:${port}`);
    await page.open(`http://127.0.0.1:${port}/`);
    await page.enter("#key", key);
    await has("Came in last", "Pricing", "From 1 source");
    await page.click("Pricing");
    await has("We charge 40 euros a month.");
  } finally {
    server.kill();
  }
  // It was another Fabula, so its address is not that of the one the last test looks for.
  page.asked.length = 0;
});

test("with an account at work nobody needs a key", async () => {
  const [home, port] = [join(folder, "../signed"), await free()];
  mkdirSync(home);
  const there = (...words) => promisify(execFile)(program, words, { cwd: home, timeout: 60_000 });
  await there("init", "Tiny", "eve@tiny.example");
  writeFileSync(join(home, "notes/pricing.md"), "# Pricing\n\nWe charge 40 euros a month.\n");
  writeFileSync(join(home, "hush"), "hush");
  let email = "mallory@tiny.example";
  const knows = await accounts(() => email);
  const address = `http://127.0.0.1:${port}`;
  writeFileSync(join(home, "fabula.toml"), `${readFileSync(join(home, "fabula.toml"))}
[server]
listen = "127.0.0.1:${port}"
[server.sign_in]
issuer = "${knows.url}"
client_id = "page"
client_secret = "file:hush"
address = "${address}"
`);
  let server;
  try {
    await there("collect");
    server = spawn(program, ["run", "--only-serve"], { cwd: home, stdio: "ignore" });
    await answers(address);
    await page.open(`${address}/`);
    await page.click("Sign in with 127.0.0.1");
    await has("does not know the mail address of that account");
    await picture("sign-in");
    email = "eve@tiny.example";
    await page.click("Sign in with 127.0.0.1");
    await has("Came in last", "Pricing");
    assert.equal(await page.get("location.search"), "");
    assert.equal(await page.get("document.cookie"), "", "no script can read what opens the page");
    await page.open(`${address}/`);
    await has("Pricing");
    await page.click("Sign out");
    await has("Your key");
    await page.open(`${address}/`);
    await has("Your key");
  } finally {
    server?.kill();
    knows.close();
  }
  page.asked.length = 0;
  page.wrong.length = 0;
});

test("the list of companies can be put in another order and narrowed to a label", async () => {
  await signIn("ben");
  await page.click("Companies", "#nav a");
  await has("3 companies", "Northwind Observatory", "Lakeside School", "evil.example");
  await picture("companies");
  await page.click("name", "#shown a");
  assert.match(await page.text(".rows li"), /^evil\.example/);
  await page.click("Customer", ".tag a");
  await has("Customer", "1 company", "Northwind Observatory");
  await lacks("Lakeside School");
  await page.back();
  await has("3 companies");
});

test("the word companies leads to the list", async () => {
  await signIn("ben");
  await page.enter("#words", "Companies");
  await page.click("All companies you talk with");
  await has("3 companies");
});

test("a company opens with its summary, what is ahead, what was said and what came in", async () => {
  await signIn("ben");
  await page.enter("#words", "northwind");
  assert.equal(asked("ask"), 0, "a name asks no model");
  await page.click("Northwind Observatory");
  await picture("company");
  const text = await page.text();
  const parts = ["Where we stand", "Coming up", "What was said", "Latest", "People", "Records"];
  assert.deepEqual(parts.toSorted((a, b) => text.indexOf(`\n${a}\n`) - text.indexOf(`\n${b}\n`)), parts);
  await has("Customer", "northwind.example", `On ${in2026("12 Jan")} they told us`, "Dome fitting", "3 mails", "meeting, call", "Mara Quist", "Invoice 17");
  await lacks("no name", "Without a title", "2026-01-12", "latest_items", "item_", "ent_");
  assert.equal(text.match(/Your offer/g).length, 1, "one thread is one row");
});

test("an answer opens to the words it rests on, in the call they were said in", async () => {
  await signIn("ben");
  await page.enter("#words", "northwind");
  await page.click("Northwind Observatory");
  await page.click("200,000 euros", "summary");
  await has("Our board gave us 200,000 euros for this year");
  await page.click("Northwind Observatory, first call", "blockquote a");
  assert.equal(await page.text("#wanted"), "Our board gave us 200,000 euros for this year");
  assert.ok(await inSight("#wanted"));
  await picture("call");
  await page.back();
  await has("What was said");
  await page.click("[1]", ".cite");
  assert.ok(await inSight("#wanted"), "a number of the summary opens at the words too");
});

const call = async (who, tool, body) => {
  const headers = { authorization: `Bearer ${keys[who]}`, "content-type": "application/json" };
  const answer = await fetch(`${base}/tools/${tool}`, { method: "POST", headers, body: JSON.stringify(body) });
  return { status: answer.status, ...(await answer.json()) };
};

test("what was read wrong is taken out, and back again", async () => {
  const opens = async () => {
    await page.click("Companies", "#nav a");
    await page.click("Northwind Observatory");
    await has("What was said");
  };
  await signIn("ben");
  await opens();
  await page.click("200,000 euros", "summary");
  await has("Is this right?");
  await page.click("Yes", ".ask button");
  await has("Kept as right.");
  await opens();
  await page.click("200,000 euros", "summary");
  await has("You said this is right.");
  await page.click("No", ".ask button");
  await picture("wrong");
  await page.click("Take it out", ".ask button");
  await has("Taken out for everyone");
  const { result: [wrong] } = await call("ann", "query", { sql: "select id, told_by from wrong_claims" });
  assert.equal(wrong.told_by, "ben");
  await page.click("Undo", ".ask button");
  await has("Is this right?");
  await call("ann", "is_right", { id: wrong.id, right: false });
  await opens();
  assert.equal(await page.get("[...document.querySelectorAll('.topic summary')].filter((one) => one.innerText.startsWith('200,000')).length"), 0);
  await call("ann", "is_right", { id: wrong.id, right: null });
});

test("two companies are one by a word of who may say so, and two again", async () => {
  const { result } = await call("ann", "query", { sql: "select id, name from entities where kind = 'organisation' and name in ('Northwind Observatory', 'Lakeside School')" });
  const pair = { a: result[0].id, b: result[1].id };
  assert.equal((await call("ben", "same", { ...pair, same: true })).status, 400, "ben is not one of those who may");
  assert.equal((await call("ann", "same", { ...pair, same: true })).status, 200);
  await signIn("ann");
  await page.click("Companies", "#nav a");
  await has("3 companies");
  await page.click("Northwind Observatory");
  await page.click("Taken together or apart", "summary");
  await has("You said they are one");
  await picture("joined");
  await page.click("Undo", ".ask button");
  await has("As it was before");
  await page.click("Companies", "#nav a");
  await has("4 companies");
  await signIn("ben");
  await page.click("Companies", "#nav a");
  await page.click("Northwind Observatory");
  await lacks("Taken together or apart", "May be the same");
});

test("words are found far down a long call", async () => {
  await signIn("ben");
  await page.enter("#words", "zebra coating");
  await picture("words");
  await page.click("A long workshop");
  assert.ok(await inSight("#wanted"));
  await has("Point 0 ", "Point 149");
  await lacks("Show more");
});

test("a mail shows its links and folds away what it copies", async () => {
  await signIn("ben");
  await page.enter("#words", "board meets march");
  await page.click("Re: Your offer");
  await has(`Mail · ${in2026("2 Feb")}, 10:00`, "The board meets on 10 March", "Copied from earlier");
  await lacks("Here is our offer", "northwind-offer");
  await page.click("Copied from earlier");
  await has("Here is our offer");
  assert.equal(await page.get("document.querySelector('.text a').href"), "https://acme.example/offers/17");
});

test("an invoice tells its amount as money", async () => {
  await signIn("ben");
  await page.enter("#words", "invoice 17");
  await page.click("Invoice 17");
  await has("€1,250.50", "1 Mar", "Northwind Observatory");
  await lacks("Currency");
});

test("a meeting names who was asked, by names known from elsewhere", async () => {
  await signIn("ben");
  await page.enter("#words", "dome fitting");
  await page.click("Dome fitting");
  await has("Meeting · ", "Ben Low", "Mara Quist");
  await lacks("Read the call");
  // One that took place leads to what was said there.
  await page.enter("#words", "site visit");
  await page.click("Northwind Observatory, site visit");
  await has("The road up here is closed when it snows");
});

test("a question is answered with sources that open, and what rests on nothing is marked", async () => {
  await signIn("ben");
  await page.enter("#words", "What does Northwind want?");
  await has("two metre dome", "[1]", "[?]", "rests on nothing that opens", "Northwind Observatory, first call");
  await lacks("item_", "Nothing you may read fits this");
  await picture("answer");
  const before = asked("ask");
  assert.equal(before, 1);
  await page.click("[1]", ".cite");
  await has("Mara Quist");
  await page.back();
  await has("two metre dome");
  assert.equal(asked("ask"), before, "going back asks and pays no second time");
});

test("hostile words are only words", async () => {
  await signIn("ben");
  await page.enter("#words", "bold");
  await page.click("<img src=x");
  await has("<img src=x onerror=\"fetch('/tools')\"> is <b>bold</b> <script>alert(2)</script>");
  assert.equal(await page.get("document.querySelectorAll('#shown img, #shown script, #shown b b, #shown a[href^=javascript]').length"), 0);
});

test("one sees what one may read, and the next person nothing of it", async () => {
  await signIn("ann");
  await page.enter("#words", "harbour capital");
  await has("Harbour Capital, terms");
  const secret = await page.get("[...document.querySelectorAll('#shown a')].find((one) => one.innerText.startsWith('Harbour Capital')).href");
  await page.click("Sign out");
  await lacks("Harbour");
  assert.equal(await page.get("localStorage.length"), 0);
  await page.enter("#key", keys.ben);
  await page.enter("#words", "harbour capital");
  await lacks("terms", "valuation");
  await page.open(secret);
  await has("nothing you may read has the id");
});

test("what is far down a very long text is found, and nothing of it is left out", async () => {
  await signIn("ben");
  await page.enter("#words", "marmalade");
  await page.click("An endless call");
  await has("Line 1100 about marmalade", "Line 1199");
  assert.ok(await inSight("#wanted"));
  await page.click("From the beginning");
  for (let n = 0; n < 5; n += 1) await page.click("Show more");
  await has("Line 0.", "Line 1199");
  await lacks("Show more");
});

test("a company brings more of what came in, and going back leads to where one was", async () => {
  await signIn("ben");
  await page.enter("#words", "lakeside");
  await page.click("Lakeside School");
  const rows = () => page.get("document.querySelectorAll('#shown h2 ~ div .rows li').length");
  const first = await rows();
  await page.click("Show more");
  assert.ok((await rows()) > first);
  await page.click("Show more");
  await has("Lake call 45", "Lake call 12");
  // Down the list, into one of them and back.
  await page.click("Companies", "#nav a");
  await page.size(1100, 300);
  await page.get("window.scrollTo(0, 150)");
  await page.click("Northwind Observatory");
  await page.back();
  assert.ok((await page.get("window.scrollY")) > 20, "the list is where it was left");
  await page.size(1100);
});

test("what someone read leaves nothing behind for the next: not in an address, not in another tab", async () => {
  await signIn("ann");
  await page.enter("#words", "valuation");
  await page.click("Harbour Capital, terms");
  assert.ok(await inSight("#wanted"));
  assert.doesNotMatch(await page.get("location.href"), /valuation|million|round/);
  const other = await page.tab();
  await other.open(`${base}/#/find/harbour`);
  assert.match(await other.text("body"), /ann[\s\S]*Harbour Capital, terms/);
  await page.click("Sign out");
  await other.until("document.querySelector('#key')", "the other tab to end too");
  assert.doesNotMatch(await other.text("body"), /ann|Harbour/);
  assert.equal(await page.get("localStorage.length"), 0);
  await page.enter("#key", keys.ben);
  await other.until("document.querySelector('#who').innerText === 'ben'", "the other tab to be Ben's too");
  await page.enter("#words", "northwind");
  assert.match(await page.text("#bar"), /ben/, "neither tab has signed the other out");
  assert.deepEqual(other.wrong, []);
});

test("an address that leads nowhere says so", async () => {
  await signIn("ben");
  await page.open(`${base}/#/open/item_nothing`);
  await has("There is nothing at this address");
  await page.click("To the start");
  await has("Companies you talk with");
});

test("nothing found is told, and a sign alone does no harm", async () => {
  await signIn("ben");
  await page.enter("#words", "qqqzzz");
  await has("Nothing you may read fits this");
  const before = asked("ask");
  await page.enter("#words", "?");
  assert.equal(asked("ask"), before);
});

test("a phone shows all of it without scrolling sideways", async () => {
  await page.size(360, 800);
  await signIn("ben");
  const fits = () => page.get("document.documentElement.scrollWidth <= innerWidth");
  assert.ok(await fits());
  assert.ok((await page.get("document.querySelector('#bar').offsetHeight")) < 70, "the names at the top are on one line");
  await page.click("Northwind Observatory");
  assert.ok(await fits());
  await picture("phone");
  await page.size(1100);
});

test("a key that is taken back ends at once, and Fabula that is gone is told", async () => {
  await signIn("ann");
  await run("key", "revoke", "ann");
  await page.enter("#words", "dome");
  await has("no longer opens anything");
  await signIn("ben");
  fabula.kill();
  await new Promise((gone) => fabula.on("exit", gone));
  const mistakes = page.wrong.length;
  await page.enter("#words", "dome");
  await has("Fabula does not answer");
  page.wrong.length = mistakes;
});

test("nothing went wrong in the page, and it asked nobody but Fabula", () => {
  assert.deepEqual(page.wrong, []);
  assert.deepEqual(page.asked.filter(({ url }) => !url.startsWith(base) && !url.startsWith("data:")), []);
});
