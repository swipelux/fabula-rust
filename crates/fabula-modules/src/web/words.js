// What the page does with words, apart from drawing them. Its tests: `node --test crates/fabula-modules/src/web/words.test.js`.

const ID = /\b(?:item|claim|ent|line|task)_[0-9a-f]{24}\b/;
/** What an answer may rest on: a page of the web too, which opens there and not here. */
const CITED = /\b(?:item|claim|ent|line|task|web)_[0-9a-f]{24}\b/;

export const isId = (text) => new RegExp(`^${ID.source}$`).test(text);

/** A question is asked of a model, which takes time and money. So only what is plainly one goes there by itself. */
export const isQuestion = (text) => /[\p{L}\p{N}].*[?？؟]\s*$/su.test(text);

/** The address if a browser may follow it. A source can name any, `javascript:` too. */
export function address(url) {
  try {
    const { protocol, href } = new URL(url);
    return protocol === "https:" || protocol === "http:" ? href : null;
  } catch {
    return null;
  }
}

/** Text as a value in SQL. */
export const quoted = (text) => `'${String(text).replaceAll("'", "''")}'`;

/** Ids as a list in SQL. What is no id is left out. */
export const listed = (ids) => [...new Set(ids)].filter(isId).map(quoted).join(", ");

const ORDERS = ["latest", "most", "name"];

/**
 * Stands for words in an address. The words themselves do not belong there: the browser keeps its history when someone signs out, and shows
 * it to whoever comes next. The mixing is that of cyrb53 by bryc, which is in the public domain.
 */
export function mark(words) {
  let [a, b] = [0xdeadbeef, 0x41c6ce57];
  for (let at = 0; at < words.length; at += 1) {
    a = Math.imul(a ^ words.charCodeAt(at), 2654435761);
    b = Math.imul(b ^ words.charCodeAt(at), 1597334677);
  }
  return `${(a >>> 0).toString(36)}${(b >>> 0).toString(36)}`;
}

/** Where the page is: `#/find/dome`, `#/open/item_…/the mark of the words to show`, `#/companies/most/customer`. */
export function place(hash) {
  const [what, main, words] = hash.replace(/^#\/?/, "").split("/").map(plainly);
  if (what === "companies") return { what, order: ORDERS.includes(main) ? main : "latest", label: words || null };
  if (what === "find" && main?.trim()) return { what, words: main.trim() };
  if (what === "open" && isId(main ?? "")) return { what, id: main, mark: words || null };
  return { what: what ? "nowhere" : "start" };
}

function plainly(part) {
  try {
    return decodeURIComponent(part);
  } catch {
    return part;
  }
}

export const toFind = (words) => `#/find/${encodeURIComponent(words)}`;
export const toCompanies = (order = "latest", label = null) => `#/companies/${order}${label ? `/${encodeURIComponent(label)}` : ""}`;
export const toOpen = (id, words) => `#/open/${id}${words ? `/${mark(words)}` : ""}`;

/**
 * A model's answer as blocks of parts. An id becomes the number of its source, by where it is first named. One that is not among the
 * sources did not open, and is marked: what stands beside it rests on nothing.
 */
export function answered(text, sources) {
  const order = [];
  const number = (id) => {
    if (!sources.some((source) => source.id === id)) return { missing: true };
    if (!order.includes(id)) order.push(id);
    return { cite: order.indexOf(id) + 1, id };
  };
  const cut = new RegExp(`\\[?(${CITED.source})\\]?|\\*\\*([^*\\n]+)\\*\\*`, "g");
  const parts = (line) => {
    const found = [];
    let from = 0;
    for (const hit of line.matchAll(cut)) {
      if (hit.index > from) found.push({ text: line.slice(from, hit.index) });
      found.push(hit[1] ? number(hit[1]) : { strong: hit[2] });
      from = hit.index + hit[0].length;
    }
    if (from < line.length) found.push({ text: line.slice(from) });
    return found;
  };
  const blocks = [];
  for (const line of text.split("\n").map((line) => line.trim())) {
    if (!line) continue;
    const point = line.match(/^(?:[-*•]|\d+[.)])\s+(.*)$/);
    const title = line.match(/^#{1,6}\s+(.*)$/);
    if (point) blocks.push({ kind: "point", parts: parts(point[1]) });
    else blocks.push({ kind: title ? "title" : "text", parts: parts(title ? title[1] : line) });
  }
  return { blocks, order };
}

/** The words that are worth marking. In a question the short ones are its grammar: what, does, from. */
function worth(words) {
  const all = words.toLowerCase().match(/[\p{L}\p{N}]{3,}/gu) ?? [];
  const long = isQuestion(words) ? all.filter((word) => word.length >= 5) : [];
  return long.length ? long : all;
}

/** Cuts a text where words of the question stand in it, in this form or a longer one. */
export function marked(text, words) {
  const wanted = worth(words);
  if (!wanted.length) return [{ text }];
  const cut = new RegExp(`(?<![\\p{L}\\p{N}])(?:${wanted.join("|")})[\\p{L}\\p{N}]*`, "giu");
  const parts = [];
  let from = 0;
  for (const hit of text.matchAll(cut)) {
    if (hit.index > from) parts.push({ text: text.slice(from, hit.index) });
    parts.push({ mark: hit[0] });
    from = hit.index + hit[0].length;
  }
  if (from < text.length) parts.push({ text: text.slice(from) });
  return parts;
}

/**
 * What of a passage to show: from the line that fits best on. `opens` is that line less who says it. It stands in the item in these very
 * words, so the item can be opened there.
 */
export function best(passage, words) {
  const fits = (line) => marked(line, words).filter((part) => part.mark).length;
  const lines = passage.split("\n").filter((line) => line.trim());
  const place = lines.reduce((held, line, at) => (fits(line) > fits(lines[held]) ? at : held), 0);
  const opens = (lines[place] ?? "").replace(/^[^:\n]{1,80}: /, "").trim().slice(0, 200).trim();
  // The marks of what a mail copies are for mail programs.
  const shown = lines.slice(place).map((line) => line.replace(/^(?:[^:\n]{1,80}: )?(?:\s*>)+\s?/, "")).filter((line) => line.trim());
  return { shown: `${place ? "… " : ""}${shown.join("\n")}`, opens };
}

/** Cuts a text around the words that a claim rests on. */
export function around(text, words) {
  const at = words ? text.indexOf(words) : -1;
  if (at < 0) return null;
  return [text.slice(0, at), words, text.slice(at + words.length)];
}

/** A day as people write it. A day without a time is kept as its midnight, and is that day everywhere. */
export function day(at, now = new Date(), locale = undefined) {
  if (!at) return "";
  const [, whole] = String(at).match(/^(\d{4}-\d{2}-\d{2})(?:T00:00:00(?:\.0+)?Z)?$/) ?? [];
  const date = whole ? new Date(`${whole}T00:00:00`) : new Date(at);
  if (Number.isNaN(date.getTime())) return String(at);
  const year = date.getFullYear() === now.getFullYear() ? undefined : "numeric";
  return new Intl.DateTimeFormat(locale, { day: "numeric", month: "short", year }).format(date);
}

/** The time of day, for what has one. */
export function clock(at, locale = undefined) {
  if (!at || !/T/.test(at) || /T00:00:00(?:\.0+)?Z$/.test(at)) return "";
  return new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit" }).format(new Date(at));
}

/** A day, and the time if it matters, up to the time when it ended. */
export function when(at, until = null, now = new Date(), locale = undefined) {
  const [from, to] = [clock(at, locale), clock(until, locale)];
  return [day(at, now, locale), from && to ? `${from}–${to}` : from].filter(Boolean).join(", ");
}

/** A model writes days as 2026-01-31. People read 31 January. */
export const prose = (text, now = new Date(), locale = undefined) =>
  text.replace(/\b\d{4}-\d{2}-\d{2}\b(?!T)/g, (found) => day(found, now, locale));

/** What a record holds, as people write it: an amount with its currency, a date as a day. */
export function valued(name, value, fields, locale = undefined) {
  if (typeof value === "number" && /^(?:amount|price|total|sum)/.test(name) && /^[a-z]{3}$/i.test(fields.currency ?? "")) {
    return new Intl.NumberFormat(locale, { style: "currency", currency: fields.currency }).format(value);
  }
  if (typeof value === "string" && /^\d{4}-\d{2}-\d{2}T[\d:.]+Z$/.test(value)) return when(value, null, new Date(), locale);
  return value;
}

/** A title without what mail programs put before it: `Re: Fwd: Your offer` is of `your offer`. */
const bare = (title) => (title ?? "").replace(/^(?:\s*(?:re|fwd?|aw|wg|sv|tr|rv|ref|отв|ответ)(?:\[\d+\])?\s*:)+\s*/i, "").trim().toLowerCase();

/**
 * What is one thing to whoever looks for it, as one row: a meeting and the call that was recorded of it, which stands for both as it has
 * the words; and the mails of one subject, for which the first stands.
 */
export function together(items) {
  const met = ["meeting", "call"];
  const made = [];
  for (const item of items) {
    const isCallOf = (one) => met.includes(one.channel) && !one.channels.includes(item.channel) && one.title === item.title && one.at?.slice(0, 10) === item.at?.slice(0, 10);
    const isMailOf = (one) => one.channel === "mail" && bare(one.title) === bare(item.title);
    const same = made.find(met.includes(item.channel) ? isCallOf : item.channel === "mail" && bare(item.title) ? isMailOf : () => false);
    if (!same) made.push({ ...item, channels: [item.channel] });
    else if (item.channel === "mail") same.together = (same.together ?? 1) + (item.together ?? 1);
    else Object.assign(same, item.channel === "call" ? item : {}, { channels: met });
  }
  return made;
}

/** What a row says of where it is from: `meeting, call`, `11 mails`. */
export const kindOf = ({ channel, channels = [channel], together: count = 1 }) =>
  count > 1 ? `${count} ${channel === "mail" ? "mails" : `× ${channel}`}` : channels.filter(Boolean).join(", ");

/** A text cut where addresses stand in it, for links. A full stop after one is not part of it. */
export function linked(text) {
  const parts = [];
  let from = 0;
  for (const hit of text.matchAll(/https?:\/\/[^\s<>"')\]]+/g)) {
    const url = hit[0].replace(/[.,;:!?]+$/, "");
    if (hit.index > from) parts.push({ text: text.slice(from, hit.index) });
    parts.push({ url, text: shortened(url) });
    from = hit.index + url.length;
  }
  if (from < text.length) parts.push({ text: text.slice(from) });
  return parts;
}

function shortened(url) {
  const bare = url.replace(/^https?:\/\/(?:www\.)?/, "").replace(/\/$/, "");
  return bare.length > 60 ? `${bare.slice(0, 57)}…` : bare;
}

/** Who took part, those with a name first and each once; and how many are left that nobody named. */
export function named(parties) {
  const seen = new Map();
  let others = 0;
  for (const one of parties) {
    const id = one.person_id ?? one.organisation_id ?? one.id;
    const name = one.name && one.name !== "no name" ? one.name : one.person_id ? null : one.organisation;
    if (name && !seen.has(id ?? name)) seen.set(id ?? name, { id, name });
    else if (!name) others += 1;
  }
  return { people: [...seen.values()], others };
}

/** `open_question` as a heading: Open question. */
export function called(name) {
  const words = String(name).replaceAll("_", " ").trim();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** Sources whose newest reading failed, and that were last read well more than a day before it. */
export function late(sources) {
  const time = (at) => (at ? new Date(at).getTime() : 0);
  return sources.filter((source) => time(source.last_run_at) - time(source.last_ok_at) > 86_400_000);
}

/** Runs of one topic, in the order they come. */
export function byTopic(claims) {
  const topics = new Map();
  for (const claim of claims) topics.set(claim.topic, [...(topics.get(claim.topic) ?? []), claim]);
  return [...topics];
}
