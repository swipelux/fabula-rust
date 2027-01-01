// The page. Everything it shows comes from the tools, asked with the reader's key, and goes in as text: never as HTML.

import {
  address, answered, around, best, byTopic, called, day, isId, isQuestion, kindOf, late, linked, listed, mark, marked, named, place, prose,
  quoted, together, toCompanies, toFind, toOpen, valued, when,
} from "./words.js";

const KEY = "fabula.key";
/** Kept in place of a key where somebody signed in: what opens the page is then a cookie that no script can read. */
const SIGNED_IN = "signed in";
/** Words that links of this browser lead to, by their mark. They go when whoever reads signs out. */
const WORDS = "fabula.words";
const MOST_WORDS = 400;
/** Lines of a text that are brought at once. */
const LINES = 200;
const at = (id) => document.getElementById(id);
const [nav, leave, who, company, box, words, shown] =
  ["nav", "leave", "who", "company", "box", "words", "shown"].map(at);

/** What the reader may use here, once they are known. */
let here = null;
/** Ends what the page before this one still waited for. */
let leaving = new AbortController();
/** Where each address was left: how far down, and how much of a list was there. Going back leads to the same place. */
const left = new Map();
/** Answers of a model, for as long as this page is open: going back must not ask and pay again. */
const answers = new Map();

/** An element with children: other elements, or text. The only way anything gets onto the page. */
function el(tag, set = {}, ...children) {
  const made = document.createElement(tag);
  for (const [name, value] of Object.entries(set)) {
    if (name === "class") made.className = value;
    else if (name === "on") made.addEventListener("click", value);
    else if (value !== null && value !== undefined && value !== false) made.setAttribute(name, value === true ? "" : value);
  }
  made.append(...children.flat(9).filter((child) => child !== null && child !== undefined && child !== false && child !== ""));
  return made;
}

const dim = (...children) => el("span", { class: "dim" }, ...children);
/** Where and when something was, on one line. */
const small = (...parts) => el("span", { class: "dim small" }, said(...parts));
/** An address that opens an item at these words. The address holds only their mark; the words are kept beside the key, for other tabs too. */
function atWords(id, words) {
  if (words) {
    if (!unkept.size) queueMicrotask(keepWords);
    unkept.set(mark(words), words);
  }
  return toOpen(id, words);
}
const unkept = new Map();
const keptWords = () => JSON.parse(localStorage.getItem(WORDS) ?? "[]");
function keepWords() {
  if (here) localStorage.setItem(WORDS, JSON.stringify([...unkept, ...keptWords().filter(([name]) => !unkept.has(name))].slice(0, MOST_WORDS)));
  unkept.clear();
}
const wordsOf = (name) => new Map(keptWords()).get(name) ?? null;
const said = (...parts) => parts.filter(Boolean).join(" · ");
const ahead = (at) => Boolean(at) && new Date(at) > new Date();
const inside = (href, ...children) => el("a", { href }, ...children);

/** A link to where a source keeps it, if a browser may follow that. */
function outside(url, text) {
  const href = address(url);
  return href && el("a", { href, target: "_blank", rel: "noopener noreferrer" }, text);
}

class Refused extends Error {}
class NoKey extends Error {}

async function ask(path, body, signal) {
  const key = localStorage.getItem(KEY);
  const headers = key === SIGNED_IN ? { "x-fabula": "page" } : { authorization: `Bearer ${key}` };
  if (body) headers["content-type"] = "application/json";
  let answer;
  try {
    answer = await fetch(path, { method: body ? "POST" : "GET", headers, body: body && JSON.stringify(body), signal });
  } catch (error) {
    if (error.name === "AbortError") throw error;
    throw new Refused("Fabula does not answer. Is it running?");
  }
  if (answer.status === 401) throw new NoKey();
  const told = await answer.json().catch(() => ({ error: `Fabula answered with ${answer.status}` }));
  if (!answer.ok) throw new Refused(told.error ?? `Fabula answered with ${answer.status}`);
  return told;
}

/** A tool's answer: what it leaves out, and what it found. */
async function tool(name, args, signal) {
  const { notes = [], result } = await ask(`/tools/${name}`, args, signal);
  return { notes, result };
}

const rows = async (sql, signal, limit = 200) => (await tool("query", { sql, limit }, signal)).result;

function show(...children) {
  shown.replaceChildren(...children.flat(9).filter(Boolean));
}

const trouble = (error) => el("p", { class: "note", role: "alert" }, error.message || "Something went wrong here; load the page again.");
/** What an answer leaves out, as a tool says it. */
const noted = (notes) => notes.map((note) => el("p", { class: "note" }, called(note)));

/** What the page still waits for. */
let awaited = [];

/** Puts a part on the page now and fills it when its answer is there, so that a slow one holds up no other. */
function later(waiting, work) {
  awaited.push(work);
  const part = el("section", { "aria-live": "polite", "aria-busy": "true" }, waiting && el("p", { class: "dim wait" }, waiting));
  work.then(
    (made) => part.replaceChildren(...[made].flat(9).filter(Boolean)),
    (error) => {
      if (error instanceof NoKey) signOut(localStorage.getItem(KEY) === SIGNED_IN ? "You were signed out. Sign in again." : "This key no longer opens anything.");
      else if (error.name !== "AbortError") part.replaceChildren(trouble(error));
    },
  ).finally(() => part.removeAttribute("aria-busy"));
  return part;
}

// ---- Who reads

/** Leaves nothing of whoever read before, in this tab. */
function forget() {
  here = null;
  now = null;
  answers.clear();
  left.clear();
  leaving.abort();
  words.value = "";
}

/** Takes the key and what was kept beside it out of this browser. The other tabs hear of it. */
function signOut(why) {
  if (localStorage.getItem(KEY) === SIGNED_IN) fetch("/sign-out", { method: "POST", headers: { "x-fabula": "page" }, keepalive: true }).catch(() => {});
  localStorage.removeItem(KEY);
  localStorage.removeItem(WORDS);
  signIn(why);
}

function signIn(why) {
  forget();
  box.hidden = leave.hidden = nav.hidden = true;
  who.textContent = "";
  company.textContent = document.title = "Fabula";
  const key = el("input", {
    id: "key", type: "password", autocomplete: "current-password", placeholder: "fab_…", required: true, spellcheck: "false",
  });
  const other = el("div", {});
  const form = el("form", { class: "key" },
    why && el("p", { class: "note", role: "alert" }, why),
    other,
    el("label", { for: "key" }, "Your key"),
    el("div", { class: "beside" }, key, el("button", { type: "submit" }, "Open")),
    el("p", { class: "dim" }, "Whoever runs Fabula makes one for you with ", el("code", {}, "fabula key add <your name>"),
      ". It stays in this browser until you sign out."));
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    localStorage.setItem(KEY, key.value.trim());
    start();
  });
  show(form);
  key.focus();
  waysIn(other);
}

/** Where Fabula knows people by the account they have at work, that comes first. */
async function waysIn(place) {
  const { sign_in } = await fetch("/ways").then((answer) => answer.json()).catch(() => ({}));
  if (sign_in) place.replaceChildren(el("p", { class: "way" }, el("a", { href: "/sign-in", class: "button" }, `Sign in with ${sign_in}`)));
}

/** They come back from signing in elsewhere with a word of how it went. */
function backFrom() {
  const how = new URLSearchParams(location.search).get("signed");
  if (!how) return null;
  history.replaceState(null, "", "/");
  if (how === "in") {
    localStorage.removeItem(WORDS);
    localStorage.setItem(KEY, SIGNED_IN);
    return null;
  }
  return how === "unknown"
    ? "Fabula does not know the mail address of that account. Ask whoever runs it to add you with it."
    : "Signing in did not work. Try it once more.";
}

async function start() {
  forget();
  if (!localStorage.getItem(KEY)) return signIn();
  show(el("p", { class: "dim wait" }, "Opening…"));
  try {
    const tools = new Set((await ask("/tools")).map((tool) => tool.name));
    if (!tools.has("about")) return show(trouble(new Refused("This page needs the module `lookup`, which is off.")));
    here = { ...(await tool("about", {})).result, tools };
  } catch (error) {
    if (error instanceof NoKey) return signOut(localStorage.getItem(KEY) === SIGNED_IN ? "You were signed out. Sign in again." : "This key opens nothing. Is it complete?");
    return show(trouble(error));
  }
  company.textContent = here.company.name;
  who.textContent = here.you;
  box.hidden = leave.hidden = false;
  nav.hidden = !here.tools.has("companies");
  words.placeholder = ["A name", here.tools.has("search") && "words", here.tools.has("ask") && "a question"].filter(Boolean).join(", ")
    .replace(/, ([^,]*)$/, " or $1");
  words.setAttribute("aria-label", words.placeholder);
  turn();
}

// ---- Start

function first(signal) {
  words.value = "";
  words.focus();
  const { sources } = here;
  if (!sources.length) return show(el("p", { class: "dim" }, "There is nothing here yet that you may read."));
  show(
    later("Looking for what came in lately…", lately(signal)),
    fresh(sources),
  );
}

/** The companies one talks with. Where there are none, as at the very start, what came in last. */
async function lately(signal) {
  const { result } = here.tools.has("companies") ? await tool("companies", { limit: 10 }, signal) : { result: { companies: [] } };
  if (!result.companies.length) {
    const newest = await rows("select id, title, channel, at from items where kind <> 'record' order by first_seen_at desc, at desc, id limit 10", signal);
    return newest.length ? part("Came in last", itemRows(newest)) : [];
  }
  return part("Companies you talk with", companyRows(result.companies),
    result.of > result.companies.length && el("p", { class: "after" }, inside(toCompanies(), `All ${result.of} companies`)));
}

/** How fresh what is here is, and what is behind. */
function fresh(sources) {
  const newest = sources.map((source) => source.last_ok_at).filter(Boolean).sort().at(-1);
  const reads = `${sources.length} ${sources.length === 1 ? "source" : "sources"}`;
  return el("div", { class: "foot" },
    el("p", { class: "dim" }, newest ? `From ${reads}, last read ${when(newest)}.` : `From ${reads}.`),
    late(sources).map((source) =>
      el("p", { class: "note" }, source.last_ok_at
        ? `${source.source} was last read on ${day(source.last_ok_at)}; what is newer is missing.`
        : `${source.source} has not been read to its end yet; some of it may be missing.`)));
}

// ---- Companies

const tag = (label) => inside(toCompanies("latest", label), called(label));

function companyRows(companies) {
  return el("ul", { class: "rows" }, companies.map((one) =>
    el("li", {},
      inside(toOpen(one.id), el("b", {}, one.name || "Without a name")),
      one.labels.map((label) => el("span", { class: "tag" }, tag(label))),
      one.stage && !one.labels.some((label) => called(label) === one.stage) && dim(one.stage),
      el("span", { class: "dim end" }, one.last_at ? said(one.last_channel, day(one.last_at)) : `first talk ${when(one.next_at)}`),
      el("p", { class: "dim more" }, said(
        one.last_title,
        one.talks > 1 && `${one.talks} talks`,
        one.last_at && one.next_at && `next ${when(one.next_at)}`)))));
}

async function allCompanies({ order, label }, signal, was) {
  const list = el("div", {});
  let from = 0;
  let next = null;
  const more = async () => {
    const { result } = await tool("companies", { order, from, limit: 50, ...(label && { label }) }, signal);
    from += result.companies.length;
    if (list.firstChild) list.firstChild.append(...companyRows(result.companies).children);
    else list.append(companyRows(result.companies));
    if (next) next.hidden = from >= result.of;
    shown.dataset.held = from;
    return result.of;
  };
  let held = await more();
  while (from < Math.min(was?.held ?? 0, held)) held = await more();
  next = waiting("Show more", more);
  next.hidden = from >= held;
  const by = (name, text) => (name === order ? el("b", {}, text) : inside(toCompanies(name, label), text));
  return headed(label ? called(label) : "Companies you talk with",
    el("p", { class: "dim" }, held
      ? [`${held} ${held === 1 ? "company" : "companies"}, by `, by("latest", "last talk"), " · ", by("most", "most talks"), " · ", by("name", "name")]
      : label ? "No company you talk with has this label." : "No company you may know of was written to or met yet."),
    label && el("p", {}, inside(toCompanies(order), "All companies")),
    list, next);
}

/** A button that brings more and can be pressed again when that failed. */
function waiting(text, work) {
  const button = el("button", { type: "button", class: "quiet", on: async () => {
    button.disabled = true;
    button.nextElementSibling?.matches(".note") && button.nextElementSibling.remove();
    try {
      await work(button);
    } catch (error) {
      if (error.name !== "AbortError") button.after(trouble(error));
    }
    button.disabled = false;
  } }, text);
  return button;
}

// ---- Find

function find(text, signal) {
  words.value = text;
  const nothing = { notes: [], result: [] };
  const named = tool("find", { name: text, limit: 8 }, signal);
  const passages = !here.tools.has("search") ? Promise.resolve(nothing) : tool("search", { words: text, limit: 12 }, signal).catch((error) => {
    // A text with no word in it, such as a number's sign, has nothing to search for.
    if (error instanceof Refused) return nothing;
    throw error;
  });
  const asks = here.tools.has("ask");
  show(
    /^(?:all )?companies$/i.test(text) && here.tools.has("companies") && el("p", {}, inside(toCompanies(), "All companies you talk with")),
    asks && inWords(text, signal),
    !asks && isQuestion(text) && el("p", { class: "dim" }, "No model answers questions here. This is what has these words:"),
    later("Looking…", companies(text, named, passages, signal)),
    later("", items(text, named, passages, asks && isQuestion(text))),
  );
}

/** A question goes to the model by itself, anything else when asked to: it takes time and money. */
function inWords(text, signal) {
  const answer = () => {
    if (!answers.has(text)) {
      const asked = tool("ask", { question: text });
      answers.set(text, asked);
      asked.catch(() => answers.delete(text));
    }
    return later("Looking it up. This can take a minute…", answers.get(text).then((told) => {
      signal.throwIfAborted();
      return answerOf(told);
    }));
  };
  if (isQuestion(text)) return answer();
  const button = el("button", { type: "button", class: "plain", on: () => button.replaceWith(answer()) }, "Answer this in words");
  return button;
}

function answerOf({ notes, result: { answer, sources } }) {
  const { blocks, order } = answered(answer, sources);
  const from = (id) => sources.find((source) => source.id === id);
  const part = ({ text, strong, cite, id, missing }) => {
    if (cite) return toSource(from(id), el("sup", { class: "cite", title: from(id).title }, `[${cite}]`));
    if (missing) return el("sup", { class: "cite", title: "This id opens nothing: do not rely on what stands beside it" }, "[?]");
    return strong ? el("strong", {}, prose(strong)) : prose(text);
  };
  const made = [];
  for (const { kind, parts } of blocks) {
    const inner = parts.map(part);
    if (kind !== "point") made.push(el("p", { class: kind }, inner));
    else if (made.at(-1)?.tagName === "UL") made.at(-1).append(el("li", {}, inner));
    else made.push(el("ul", {}, el("li", {}, inner)));
  }
  const loose = blocks.some(({ parts }) => parts.some(({ missing }) => missing));
  return [
    noted(notes.filter((note) => !/_[0-9a-f]{24}/.test(note))),
    loose && el("p", { class: "note" }, "What stands beside [?] rests on nothing that opens. Do not rely on it."),
    el("div", { class: "answer" }, made),
    el("ol", { class: "rests" }, order.map(from).map((source) =>
      el("li", {},
        source.quote && el("q", {}, source.quote), " ",
        toSource(source, source.title || source.id), " ", small(source.channel, day(source.at))))),
  ];
}

/** A claim leads to the words it rests on, in the item they stand in. */
const linkOf = ({ id, item, quote }) => (item ? atWords(item, quote) : toOpen(id));
/** A page of the web opens there. */
const toSource = (source, child) => (source.id.startsWith("web_") ? outside(source.url, child) ?? child : inside(linkOf(source), child));

async function companies(text, named, passages, signal) {
  const { notes, result: { entities } } = await named;
  if (entities.length) {
    const list = el("div", {}, entityRows(entities));
    const all = notes.length > 0 && waiting("Show more", async (button) => {
      const { result } = await tool("find", { name: text, limit: 50 }, signal);
      list.replaceChildren(entityRows(result.entities));
      button.remove();
    });
    return [list, all];
  }
  // A question names no company in full. Those that took part in what was found are most likely meant.
  const found = (await passages).result.map((passage) => passage.item_id);
  if (!found.length) return [];
  const { result } = await tool("find", { items: found, limit: 4 }, signal);
  return result.entities.length > 0 && [el("p", { class: "dim" }, "In talks with"), entityRows(result.entities)];
}

/** What tells it from another of the same name: where someone works, or where a company is on the web. */
const apart = ({ kind, name, organisation, domains }) => {
  const place = kind === "person" ? organisation : domains[0];
  return said(kind === "person" && "person", place !== name && place !== "no name" && place);
};

const entityRows = (entities) => el("ul", { class: "rows" }, entities.map((one) =>
  el("li", {},
    inside(toOpen(one.id), el("b", {}, one.name)),
    one.labels.map((label) => el("span", { class: "tag" }, tag(label))),
    dim(apart(one)),
    el("span", { class: "dim end" }, `${one.items} ${one.items === 1 ? "item" : "items"}`))));

async function items(text, named, passages, isAnswered) {
  const [{ result }, { result: found, notes }] = await Promise.all([named, passages]);
  const seen = new Map();
  for (const item of result.items) seen.set(item.id, { ...item, id: item.id });
  for (const { item_id: id, text: passage, ...item } of found) {
    if (!seen.get(id)?.passage) seen.set(id, { ...item, id, passage });
  }
  if (!seen.size) {
    // Beside an answer it would say the opposite.
    if (result.entities.length || isAnswered) return [];
    return el("p", {}, here.tools.has("search")
      ? "Nothing you may read fits this. Try other words, or fewer of them."
      : "Nothing goes by this name. Words inside texts are not looked for here, as the module `search` is off.");
  }
  const more = notes.filter(() => found.length);
  return [
    el("ul", { class: "rows" }, together([...seen.values()]).map((item) => itemRow(item, text))),
    more.length > 0 && el("p", { class: "dim" }, "There is more. Add a word to narrow it down."),
  ];
}

function itemRow({ id, title, at, passage, ...item }, text = "") {
  const { shown: seen, opens } = passage ? best(passage, text) : {};
  const cut = seen && marked(seen, text);
  // Found by its title, or by words that only look like these: what it begins with says nothing then.
  const fits = cut?.some((part) => part.mark);
  return el("li", {},
    inside(atWords(id, fits ? opens : null), title || `A ${item.channel} item without a title`),
    el("span", { class: "dim end" }, said(kindOf(item), day(at))),
    fits && el("p", { class: "dim passage" }, cut.map((part) => (part.mark ? el("mark", {}, part.mark) : part.text))));
}

// ---- Open

async function open(id, wanted, signal) {
  words.value = "";
  if (id.startsWith("ent_")) return entity(id, signal);
  if (id.startsWith("item_")) return item(id, wanted, signal);
  const { notes, result } = await tool("open", { id }, signal);
  if (id.startsWith("claim_")) return claim(result, notes);
  const { id: _, title, name, text, ...rest } = result;
  return headed(title ?? name ?? text ?? id, noted(notes), plain(rest));
}

function headed(title, ...rest) {
  document.title = `${title} · ${here.company.name}`;
  return [el("h1", {}, title), ...rest];
}

const part = (title, ...children) => [el("h2", {}, title), ...children];

/** What a module we do not know says of something: as a list of its words. */
function plain(value) {
  if (value === null || value === undefined || value === "") return null;
  if (Array.isArray(value)) return value.length ? el("ul", {}, value.map((one) => el("li", {}, plain(one)))) : null;
  if (typeof value === "object") {
    const held = Object.entries(value).map(([name, one]) => [name, plain(one)]).filter(([, one]) => one !== null);
    return held.length ? el("dl", {}, held.map(([name, one]) => [el("dt", {}, called(name)), el("dd", {}, one)])) : null;
  }
  const text = String(value);
  return isId(text) ? inside(toOpen(text), text) : outside(text, text) ?? text;
}

const valueOf = (claim) => {
  try {
    return JSON.parse(claim.value);
  } catch {
    return claim.value;
  }
};
const told = (claim) => {
  const value = valueOf(claim);
  return typeof value === "object" && value !== null ? plain(value) : prose(String(value));
};

/** Names as links, and how many there are that nobody named. */
function namesOf(list, what = "without a name") {
  const { people, others } = named(list);
  return [
    people.map((one, place) => [place ? ", " : "", one.id ? inside(toOpen(one.id), one.name) : one.name]),
    others > 0 && dim(people.length ? ` and ${others} ${what}` : `${others} ${what}`),
  ];
}

const KNOWN = new Set([
  "id", "kind", "name", "labels", "names", "people", "organisations", "claims", "latest_items", "coming_up", "records", "items", "last_at",
  "sections", "written_at", "newer", "stage", "conflicts", "latest_items_held", "links",
]);
/** Keys a person can use: where they are on the web. The others are ids of other systems. */
const PLACES = { domain: (value) => `https://${value}`, github: (value) => `https://github.com/${value}` };
/** Answers to one question that are shown at once. */
const FEW = 5;

const itemRows = (items) => el("ul", { class: "rows" }, together(items).map((one) => itemRow(one)));

/** The latest items, and more of them when asked. */
function newest(id, items, held, signal) {
  const list = el("div", {}, itemRows(items));
  const next = items.length < held && waiting("Show more", async (button) => {
    const { result } = await tool("open", { id, from: items.length }, signal);
    items.push(...result.latest_items);
    list.replaceChildren(itemRows(items));
    button.hidden = !result.latest_items.length || items.length >= held;
  });
  return [list, next];
}

async function entity(id, signal) {
  const written = here.tools.has("page");
  const { result } = await tool(written ? "page" : "open", written ? { entity: id } : { id }, signal);
  const { name, labels, names, people, organisations, claims, latest_items: latest, coming_up: coming, records } = result;
  const { sections = [], stage, conflicts, newer, links } = result;
  const places = names.filter((one) => PLACES[one.kind]).map((one) => outside(PLACES[one.kind](one.value), one.value));
  const aliases = names.filter((one) => one.kind === "name" && one.value !== name).map((one) => one.value);
  const others = Object.entries(result).filter(([word]) => !KNOWN.has(word));
  // A CRM has a record for each of its people, and they are named above.
  const above = new Set(people.map((one) => one.name));
  const kept = records.filter((one) => !above.has(one.title));
  return headed(name === "no name" ? "Someone without a name" : name,
    el("p", { class: "dim about" },
      labels.map((label) => el("span", { class: "tag" }, tag(label))),
      // A stage may go by the same word as a label.
      stage && !labels.some((label) => called(label) === stage.title) && el("span", { class: "tag" }, stage.title),
      organisations.length > 0 && el("span", {}, "At ", namesOf(organisations)),
      places.slice(0, 4), aliases.length > 0 && el("span", {}, `also ${aliases.slice(0, 4).join(", ")}`)),
    sections.length > 0 && later("", lines(sections, signal)),
    newer > 0 && el("p", { class: "dim" }, `Written ${day(result.written_at)}. ${newer} newer ${newer === 1 ? "item is" : "items are"} below.`),
    written && !sections.length && latest.length > 0 && el("p", { class: "dim" }, "No summary yet. It is written once enough of the talks were read."),
    conflicts && part("Who is right?", el("ul", { class: "rows" }, conflicts.map((one) =>
      el("li", {}, `${called(one.topic)}: ${one.value_a} in ${one.source_a}, ${one.value_b} in ${one.source_b}`)))),
    coming.length > 0 && part("Coming up", el("ul", { class: "rows" }, coming.map((one) =>
      el("li", {}, inside(toOpen(one.id), one.title || "A meeting"), el("span", { class: "dim end" }, when(one.at)))))),
    claims.length > 0 && part("What was said", byTopic(claims).map(([topic, held]) => topicOf(topic, held, signal))),
    others.map(([word, value]) => {
      const made = plain(value);
      return made && part(called(word), made);
    }),
    latest.length > 0 && part("Latest", newest(id, latest, result.latest_items_held, signal)),
    people.length > 0 && part("People", el("p", {}, namesOf(people))),
    kept.length > 0 && part("Records", itemRows(kept)),
    links && twins(links),
    !latest.length && !coming.length && !records.length && el("p", { class: "dim" }, "Nothing else is held of it."));
}

/** A page's lines, each with the numbers of what it rests on. A number leads to the words themselves. */
async function lines(sections, signal) {
  const all = sections.flatMap((section) => section.lines);
  const behind = await rows(
    `select v.line_id, v.item_id, v.quote, i.title, i.channel, i.at from page_evidence v join items i on i.id = v.item_id
     where v.line_id in (${listed(all.map((line) => line.id))}) order by v.ord`, signal, 500);
  const numbers = new Map();
  const number = (item) => {
    if (!numbers.has(item)) numbers.set(item, numbers.size + 1);
    return numbers.get(item);
  };
  const cites = (line) => {
    const its = behind.filter((one) => one.line_id === line.id);
    const once = its.filter((one, place) => its.findIndex((other) => other.item_id === one.item_id) === place);
    return once.map((one) => inside(atWords(one.item_id, one.quote),
      el("sup", { class: "cite", title: `${said(one.title, one.channel, day(one.at))}: “${one.quote}”` }, `[${number(one.item_id)}]`)));
  };
  return sections.map((section) => part(section.title, section.lines.map((line) => el("p", {}, prose(line.text), "\u00a0", cites(line)))));
}

/** The answers to one question. Each opens to the words it rests on. */
function topicOf(topic, claims, signal) {
  const fold = (one) => {
    const body = el("div", {});
    const made = el("details", {}, el("summary", {}, told(one), " ", small(one.kind === "decided" && "decided", day(one.at))), body);
    made.addEventListener("toggle", () => {
      if (made.open && !body.firstChild) {
        body.append(later("Opening…", tool("open", { id: one.id }, signal).then(({ result }) => behindIt(result))));
      }
    });
    return made;
  };
  const rest = claims.slice(FEW);
  const more = rest.length > 0 && el("button", { type: "button", class: "plain", on: () => more.replaceWith(...rest.map(fold)) }, `${rest.length} more`);
  return el("div", { class: "topic" }, el("h3", {}, called(topic)), el("div", {}, claims.slice(0, FEW).map(fold), more));
}

const behindIt = (claim) => [
  claim.evidence.map((one) => el("blockquote", {}, el("q", {}, one.quote), " ",
    inside(atWords(one.item_id, one.quote), one.title || "Without a title"), " ", small(one.channel, day(one.at)))),
  !claim.evidence.length && claim.by && el("p", { class: "dim" }, `Told by ${claim.by}`),
  claim.kind === "said" && here.tools.has("is_right") && isRight(claim),
];

/** Asks whoever reads the words whether what was made of them is right. What they say can be taken back as long as the page is open. */
function isRight({ id, right_by: by }) {
  const place = el("div", { class: "ask" });
  const say = (right, why) => tool("is_right", { id, right, ...(why && { why }) });
  const asks = () => place.replaceChildren(
    el("span", { class: "dim" }, by ? `${by === here.you ? "You" : by} said this is right.` : "Is this right?"),
    !by && waiting("Yes", async () => {
      await say(true);
      kept("Kept as right.");
    }),
    waiting("No", async () => wrong()));
  const wrong = () => {
    const why = el("input", { type: "text", placeholder: "What is wrong? You may leave it empty", "aria-label": "What is wrong", maxlength: "500" });
    place.replaceChildren(why, waiting("Take it out", async () => {
      await say(false, why.value.trim());
      kept("Taken out for everyone. It stays out when the text is read again.");
    }));
    why.focus();
  };
  const kept = (words) => place.replaceChildren(el("span", { class: "dim" }, words), waiting("Undo", async () => {
    await say(null);
    by = null;
    asks();
  }));
  asks();
  return place;
}

/** What may be the same company or person, and why it was taken for one where it was. It comes to those alone who may say so. */
function twins(links) {
  const maybe = links.filter((one) => one.state === "proposed");
  const held = links.filter((one) => one.state !== "proposed");
  return [
    maybe.length > 0 && part("May be the same", some(maybe.map((one) => twin(one, [["The same", true], ["Not the same", false]])))),
    held.length > 0 && el("details", { class: "quoted" }, el("summary", {}, "Taken together or apart"),
      some(held.map((one) => twin(one, one.by === "fabula" ? [["These are two", false]] : [["Undo", null]])))),
  ];
}

const some = (rows) => {
  const rest = rows.slice(FEW);
  const list = el("ul", { class: "rows" }, rows.slice(0, FEW));
  const more = rest.length > 0 && el("button", { type: "button", class: "plain", on: () => { list.append(...rest); more.remove(); } }, `${rest.length} more`);
  return [list, more];
};

function twin(one, choices) {
  const does = el("span", { class: "ask end" });
  const say = (same) => tool("same", { a: one.record, b: one.other_record, same });
  const offers = (list) => does.replaceChildren(...list.map(([words, same]) => waiting(words, async () => {
    await say(same);
    if (same === null) does.replaceChildren(el("span", { class: "dim" }, "As it was before. Load the page again to see it."));
    else does.replaceChildren(el("span", { class: "dim" }, same ? "Now one." : "Kept apart."), waiting("Undo", async () => {
      await say(null);
      offers(choices);
    }));
  })));
  offers(choices);
  const why = one.by === "fabula" ? called(one.because) : `${one.by === here.you ? "You" : one.by} said ${one.state === "joined" ? "they are one" : "they are two"}`;
  const other = one.state === "joined" ? `${one.name} and ${one.other_name}` : inside(toOpen(one.other_entity_id), one.other_name);
  return el("li", {}, el("span", {}, other), does, el("p", { class: "dim more" }, why));
}

function claim(result, notes) {
  return headed(told(result),
    el("p", { class: "dim" }, said(called(result.topic), result.kind === "decided" && "decided", day(result.at))),
    noted(notes), behindIt(result),
    result.entity_id && el("p", {}, "About ", inside(toOpen(result.entity_id), result.entity || "a company or a person")));
}

/** Text with its addresses as links. */
const flowing = (text) => linked(text).map((part) => (part.url ? outside(part.url, part.text) ?? part.text : part.text));

/** What is folded away in a talk: what a mail copies from the one before, and what came with it as a file. */
const FOLDED = { quoted: "Copied from earlier", file: "What a file says that came with it" };

/** Lines as a talk: a name where another begins to speak. */
function talk(text, wanted) {
  let mark = wanted;
  let speaker = null;
  let fold = null;
  let folded = null;
  return (lines) => {
    for (const line of lines) {
      const cut = around(line.text, mark);
      const who = line.speaker && line.speaker !== speaker && el("b", {}, `${line.speaker} `);
      if (line.role === "body") speaker = line.speaker;
      const made = el("p", { class: line.role === "body" ? "" : "dim" }, who,
        cut ? [flowing(cut[0]), el("mark", { id: "wanted" }, flowing(cut[1])), flowing(cut[2])] : flowing(line.text));
      if (line.role !== folded) fold = null;
      folded = line.role;
      if (!FOLDED[line.role]) {
        text.append(made);
      } else {
        if (!fold) text.append(fold = el("details", { class: "quoted" }, el("summary", {}, FOLDED[line.role])));
        fold.append(made);
        if (cut) fold.open = true;
      }
      if (cut) mark = null;
    }
  };
}

/** Fields that are said elsewhere on the page, or to programs only. */
const ELSEWHERE = new Set(["thread", "ends_at", "link", "attachments"]);

async function item(id, wanted, signal) {
  let from = 0;
  if (wanted) {
    const [line] = await rows(
      `select ord from lines where item_id = ${quoted(id)} and instr(text, ${quoted(wanted)}) > 0 order by ord limit 1`, signal);
    // Far down a long text, it opens a little above the words.
    from = line && line.ord >= LINES ? line.ord - 5 : 0;
  }
  const { result } = await tool("open", { id, from, lines: LINES }, signal);
  const fields = result.fields ?? {};
  const text = el("div", { class: "text" });
  const add = talk(text, wanted);
  add(result.lines);
  const shownAs = Object.entries(fields).filter(([name]) => !ELSEWHERE.has(name)).map(([name, value]) => [name, valued(name, value, fields), value]);
  // The amounts tell it already.
  const money = shownAs.some(([, made, value]) => typeof value === "number" && made !== value);
  const others = Object.fromEntries(shownAs.filter(([name]) => !(money && name === "currency")));
  const attached = [fields.attachments ?? []].flat().filter((name) => name && name !== "a file with no name");
  const { people, others: nameless } = named(result.parties);
  return headed(result.title || people[0]?.name || "Without a title",
    el("p", { class: "dim" }, said(called(result.channel), when(result.at, fields.ends_at)),
      result.url && [" · ", outside(result.url, "Open at its source")],
      fields.link && ahead(fields.ends_at ?? result.at) && [" · ", outside(fields.link, "Join")],
      result.call_id && [" · ", inside(toOpen(result.call_id), "Read the call")]),
    result.gone_at && el("p", { class: "note" }, `Deleted at its source on ${day(result.gone_at)}`),
    people.length + nameless > 0 && el("p", { class: "dim" }, namesOf(result.parties, nameless === 1 ? "other" : "others")),
    attached.length > 0 && el("p", { class: "dim" }, `Attached: ${attached.join(", ")}`),
    from > 0 && el("p", {}, inside(toOpen(id), "From the beginning")),
    plain(others), text, rest(id, from + result.lines.length, result.lines_held, add, signal));
}

/** The rest of a long text, a stretch at a time. */
function rest(id, next, held, add, signal) {
  return next < held && waiting("Show more", async (button) => {
    const { result } = await tool("open", { id, from: next, lines: LINES }, signal);
    add(result.lines);
    next += result.lines.length;
    button.hidden = !result.lines.length || next >= held;
  });
}

// ---- Where to

/** The visit the page shows, by its number in the browser's history. Numbers begin anew above those of a page before this one. */
let now = null;
let visits = Date.now();

function turn() {
  if (!here) return;
  if (now) left.set(now.visit, { down: window.scrollY, held: Number(shown.dataset.held ?? 0) });
  delete shown.dataset.held;
  leaving.abort();
  leaving = new AbortController();
  const { signal } = leaving;
  // A visit that has a number already is one we came back to.
  const was = left.get(history.state?.visit);
  if (!was) history.replaceState({ visit: (visits += 1) }, "");
  now = { visit: history.state.visit };
  const to = place(location.hash);
  document.title = to.what === "find" ? `${to.words} · ${here.company.name}` : here.company.name;
  window.scrollTo(0, 0);
  awaited = [];
  go(to, signal, was);
  if (was) settled(Promise.allSettled(awaited), signal, () => window.scrollTo(0, was.down));
}

/** Shows what an address is of. */
function go(to, signal, was) {
  if (to.what === "start") return first(signal);
  if (to.what === "find") return find(to.words, signal);
  words.value = "";
  if (to.what === "nowhere") return show(el("p", {}, "There is nothing at this address. "), el("p", {}, inside("#/", "To the start")));
  const work = to.what === "companies" ? allCompanies(to, signal, was) : open(to.id, to.mark && wordsOf(to.mark), signal);
  show(later(to.what === "companies" ? "Looking for the companies you talk with…" : "Opening…", work));
  settled(work, signal, () => {
    // Whoever goes by keyboard, or has it read out, goes on from what was opened and not from the top of the page.
    shown.focus({ preventScroll: true });
    if (!was) at("wanted")?.scrollIntoView({ block: "center" });
  });
}

/** Does something once an answer is on the page, unless one has gone on meanwhile. */
function settled(work, signal, then) {
  Promise.resolve(work).then(() => requestAnimationFrame(() => signal.aborted || then()), () => {});
}

box.addEventListener("submit", (event) => {
  event.preventDefault();
  const text = words.value.trim();
  if (!text) return;
  // The same words again are asked again.
  if (location.hash === toFind(text)) turn();
  else location.hash = toFind(text);
});
leave.addEventListener("click", () => {
  history.replaceState(null, "", "/");
  signOut();
});
addEventListener("hashchange", turn);
// Another tab signed out, or someone else signed in there: nothing of the one before may stay in this one.
addEventListener("storage", ({ key, newValue }) => {
  if (key !== KEY && key !== null) return;
  history.replaceState(null, "", "/");
  if (newValue) start();
  else signIn();
});
addEventListener("keydown", (event) => {
  const typing = /^(?:INPUT|TEXTAREA)$/.test(document.activeElement?.tagName);
  if (event.key !== "/" || typing || event.metaKey || event.ctrlKey || box.hidden) return;
  event.preventDefault();
  words.select();
});
history.scrollRestoration = "manual";

const why = backFrom();
if (why) signIn(why);
else start();
