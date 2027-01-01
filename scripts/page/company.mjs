// A made-up company with everything the page has to show, and a stand-in for its model.

import { cpSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";

const DAY = 86_400_000;
const iso = (days) => new Date(Date.now() + days * DAY).toISOString();
export const AHEAD = iso(10);

/** Copies examples/acme and adds what it lacks: a meeting that was and one ahead, a long call, hostile words. */
export function company(repository, folder, port, model) {
  cpSync(join(repository, "examples/acme"), folder, { recursive: true, filter: (path) => !/fabula\.db/.test(path) });
  cpSync(join(repository, "examples/adapter-python"), join(folder, "../adapter-python"), { recursive: true });
  const put = (path, text) => writeFileSync(join(folder, path), typeof text === "string" ? text : JSON.stringify(text));
  mkdirSync(join(folder, "calendar"));
  const meeting = (uid, at, title) => `BEGIN:VEVENT\nUID:${uid}\nDTSTART:${at.replace(/[-:]|\.\d+/g, "")}\nDURATION:PT30M\nSUMMARY:${title}\n`
    + "ORGANIZER:mailto:ben@acme.example\nATTENDEE;PARTSTAT=ACCEPTED:mailto:ben@acme.example\nATTENDEE;PARTSTAT=ACCEPTED:mailto:mara@northwind.example\nEND:VEVENT\n";
  put("calendar/all.ics", `BEGIN:VCALENDAR\nVERSION:2.0\n${meeting("1", "2026-01-20T09:00:00Z", "Northwind Observatory, site visit")}${meeting("2", AHEAD, "Dome fitting")}END:VCALENDAR\n`);
  const head = (title, date, who) => `---\ntitle: ${title}\ndate: ${date}\nparticipants: Ben Low <ben@acme.example>, ${who}\n---\n`;
  const point = (n) => (n === 120 ? "Mara: The coating of the mirror peels at the zebra edge." : `${n % 2 ? "Ben" : "Mara"}: Point ${n} of the workshop about mounts.`);
  put("calls/workshop.md", head("A long workshop", "2026-01-22", "Mara Quist <mara@northwind.example>") + Array.from({ length: 150 }, (_, n) => point(n)).join("\n"));
  // One with more talks than fit on its page, and one with more lines than are read at once.
  for (let n = 1; n <= 45; n += 1) put(`calls/lake-${n}.md`, `${head(`Lake call ${n}`, `2025-${String(1 + (n % 12)).padStart(2, "0")}-${String(1 + (n % 28)).padStart(2, "0")}`, "Jo Park <jo@lakeside.example>")}Jo: Talk ${n}.\n`);
  put("calls/endless.md", head("An endless call", "2025-06-01", "Jo Park <jo@lakeside.example>") + Array.from({ length: 1200 }, (_, n) => `${n % 2 ? "Ben" : "Jo"}: Line ${n}${n === 1100 ? " about marmalade" : ""}.`).join("\n"));
  put("calls/hostile.md", `${head("<img src=x onerror=alert(1)> talk", "2026-01-21", "Eve <eve@evil.example>")}Eve: The <img src=x onerror="fetch('/tools')"> is <b>bold</b> <script>alert(2)</script>, open javascript:alert(3).\n`);
  const config = readFileSync(join(folder, "fabula.toml"), "utf8").replace("[modules]\n", `[server]
listen = "127.0.0.1:${port}"

[sources.calendar]
adapter = "ics"
audience = "everyone"
config = { file = "calendar/all.ics", read_by = "audience" }

[models.standin]
provider = "openai"
model = "stand-in"
url = "${model}"
audiences = ["everyone", "lists"]

[modules]
reading = { model = "standin" }
pages = { model = "standin", least_claims = 1 }
ask = { model = "standin" }
joins = { who = "owners" }
`);
  put("fabula.toml", config);
}

/** Answers as a model would, by rules: it reads two sentences, writes a line for each claim, and looks up what it is asked. */
export async function standIn() {
  const said = [
    ["wants", "They need a two metre dome before winter.", "We need a two metre dome before the winter season"],
    ["budget", "200,000 euros for 2026-12-31", "Our board gave us 200,000 euros for this year"],
  ];
  const reply = ({ messages, tools }) => {
    const text = messages.at(-1).content;
    if (messages[0].content.startsWith("You write a page")) {
      const claims = text.split("\n").map((line) => line.split(" | ")).filter(([id]) => /^claim_/.test(id));
      return { content: JSON.stringify({ lines: claims.map(([id, day]) => ({ section: "Where we stand", text: `On ${day} they told us what they need.`, cites: [id] })) }) };
    }
    if (!tools) {
      const answers = said.filter(([, , quote]) => text.includes(quote)).map(([question, value, quote]) => ({ question, value, quotes: [quote] }));
      return { content: JSON.stringify({ answers }) };
    }
    if (messages.at(-1).role === "user") {
      return { content: "", tool_calls: [{ id: "1", type: "function", function: { name: "search", arguments: JSON.stringify({ words: "dome winter season" }) } }] };
    }
    const { result: [first] } = JSON.parse(text);
    return { content: `They want a **two metre dome** [${first.item_id}].\n\n- One guess [item_${"0".repeat(24)}]` };
  };
  const server = createServer(async (request, answer) => {
    let body = "";
    for await (const some of request) body += some;
    answer.setHeader("content-type", "application/json");
    answer.end(JSON.stringify({ choices: [{ message: { role: "assistant", ...reply(JSON.parse(body)) }, finish_reason: "stop" }], usage: {} }));
  });
  await new Promise((up) => server.listen(0, "127.0.0.1", up));
  return { url: `http://127.0.0.1:${server.address().port}`, close: () => server.close() };
}

/** Says who somebody is, as the account one has at work does: whoever comes is `email`. */
export async function accounts(email) {
  let nonce = null;
  const server = createServer((request, answer) => {
    const here = `http://127.0.0.1:${server.address().port}`;
    const { pathname, searchParams } = new URL(request.url, here);
    if (pathname === "/auth") {
      nonce = searchParams.get("nonce");
      answer.writeHead(302, { location: `${searchParams.get("redirect_uri")}?code=yes&state=${searchParams.get("state")}` });
      return answer.end();
    }
    const part = (value) => Buffer.from(JSON.stringify(value)).toString("base64url");
    const told = { iss: here, aud: "page", exp: Date.now() / 1000 + 600, nonce, email: email(), email_verified: true };
    answer.setHeader("content-type", "application/json");
    answer.end(JSON.stringify(pathname === "/token"
      ? { id_token: `${part({})}.${part(told)}.seal` }
      : { authorization_endpoint: `${here}/auth`, token_endpoint: `${here}/token` }));
  });
  await new Promise((up) => server.listen(0, "127.0.0.1", up));
  return { url: `http://127.0.0.1:${server.address().port}`, close: () => server.close() };
}
