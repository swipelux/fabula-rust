import assert from "node:assert/strict";
import { test } from "node:test";
import {
  address, answered, around, best, byTopic, called, clock, day, isId, isQuestion, kindOf, late, linked, listed, mark, marked, named, place, prose,
  quoted, together, toCompanies, toFind, toOpen, valued, when,
} from "./words.js";

const item = `item_${"0".repeat(24)}`;
const claim = `claim_${"a".repeat(24)}`;
const unknown = `item_${"f".repeat(24)}`;

test("only an address a browser may follow becomes a link", () => {
  assert.equal(address("https://a.example/x"), "https://a.example/x");
  for (const bad of ["javascript:alert(1)", " JavaScript:alert(1)", "data:text/html,x", "file:///etc/hosts", "", null, "/x"]) {
    assert.equal(address(bad), null, String(bad));
  }
});

test("what goes into SQL stays a value", () => {
  assert.equal(quoted("it's' --"), "'it''s'' --'");
  assert.equal(listed([item, item, "x') or 1=1 --", claim]), `'${item}', '${claim}'`);
  assert.equal(isId(`${item}'`), false);
});

test("an answer's ids become numbers, in the order they are named", () => {
  const text = `They want a **dome** [${claim}, ${item}].\n\n- One [${item}]\n- Two [${unknown}]`;
  const { blocks, order } = answered(text, [{ id: item }, { id: claim }]);
  assert.deepEqual(order, [claim, item]);
  assert.deepEqual(blocks.map((block) => block.kind), ["text", "point", "point"]);
  assert.deepEqual(blocks[0].parts, [
    { text: "They want a " }, { strong: "dome" }, { text: " " }, { cite: 1, id: claim }, { text: ", " }, { cite: 2, id: item }, { text: "." },
  ]);
  assert.deepEqual(blocks[1].parts[1], { cite: 2, id: item });
  assert.deepEqual(blocks[2].parts[1], { missing: true });
});

test("only a plain question goes to a model by itself", () => {
  for (const yes of ["Who decides?", "谁决定？", "من يقرر؟ "]) assert.equal(isQuestion(yes), true, yes);
  for (const no of ["northwind", "who decides", "a?b", "?", " ?? "]) assert.equal(isQuestion(no), false, no);
});

test("where the page is goes there and back", () => {
  assert.deepEqual(place(toFind("50% off / dome #1?")), { what: "find", words: "50% off / dome #1?" });
  assert.deepEqual(place(toOpen(item, "a / b")), { what: "open", id: item, mark: mark("a / b") });
  assert.deepEqual(place(toOpen(item)), { what: "open", id: item, mark: null });
  assert.ok(!decodeURIComponent(toOpen(item, "a valuation of four million")).includes("million"));
  assert.notEqual(mark("a valuation of four million"), mark("a valuation of five million"));
  assert.deepEqual(place(toCompanies("most", "big / customer")), { what: "companies", order: "most", label: "big / customer" });
  assert.deepEqual(place("#/companies/sideways"), { what: "companies", order: "latest", label: null });
  for (const none of ["", "#/"]) assert.deepEqual(place(none), { what: "start" }, none);
  for (const none of ["#/find/", "#/open/item_x", "#/find/%20", "#/away"]) assert.deepEqual(place(none), { what: "nowhere" }, none);
  assert.equal(place("#/find/100%").words, "100%");
});

test("words are marked in longer forms too, and never inside another word", () => {
  const shown = (text, words) => marked(text, words).map((part) => (part.mark ? `<${part.mark}>` : part.text)).join("");
  assert.equal(shown("Domes and a dome, not a condome.", "dome (new"), "<Domes> and a <dome>, not a condome.");
  assert.equal(shown("Счёт и счета", "счёт?"), "<Счёт> и счета");
  assert.equal(shown("a+b", "+ a"), "a+b");
  assert.equal(shown("What came from Northwind", "What do we have from northwind?"), "What came from <Northwind>");
});

test("a passage opens at the line that fits best, in the item's own words", () => {
  const passage = "Ben: Hello.\nMara: The dome leaks: every winter.\nBen: I see.";
  assert.deepEqual(best(passage, "dome winter"), {
    shown: "… Mara: The dome leaks: every winter.\nBen: I see.", opens: "The dome leaks: every winter.",
  });
  assert.deepEqual(best(passage, "roof"), { shown: passage, opens: "Hello." });
  assert.deepEqual(best("", "x"), { shown: "", opens: "" });
  assert.deepEqual(best("Hi.\n>> > On Friday the dome came.\n>>\n> Good", "dome"), {
    shown: "… On Friday the dome came.\nGood", opens: ">> > On Friday the dome came.",
  });
});

test("the words a claim rests on are cut out as they stand", () => {
  assert.deepEqual(around("We need it by May.", "by May"), ["We need it ", "by May", "."]);
  assert.equal(around("We need it.", "by May"), null);
  assert.equal(around("We need it.", null), null);
});

test("a day without a time is the same day everywhere", () => {
  const now = new Date("2026-06-01T00:00:00");
  assert.equal(day("2026-01-12", now, "en-GB"), "12 Jan");
  assert.equal(day("2026-01-12T00:00:00Z", now, "en-GB"), "12 Jan");
  assert.equal(day("2025-01-12", now, "en-GB"), "12 Jan 2025");
  assert.equal(day("soon", now), "soon");
  assert.equal(day(null), "");
});

test("a source is late when a newer reading failed for more than a day", () => {
  const ok = { last_ok_at: "2026-01-10T00:00:00Z", last_run_at: "2026-01-10T01:00:00Z" };
  const behind = { last_ok_at: "2026-01-01T00:00:00Z", last_run_at: "2026-01-10T01:00:00Z" };
  const never = { last_ok_at: null, last_run_at: "2026-01-10T01:00:00Z" };
  assert.deepEqual(late([ok, behind, never]), [behind, never]);
});

test("names read as words, and claims come by their topic", () => {
  assert.equal(called("price_reaction"), "Price reaction");
  const [a, b, c] = [{ topic: "wants", n: 1 }, { topic: "budget" }, { topic: "wants", n: 2 }];
  assert.deepEqual(byTopic([a, b, c]), [["wants", [a, c]], ["budget", [b]]]);
});

test("a time is told where there is one, and to when it lasted", () => {
  const now = new Date("2026-06-01T00:00:00");
  const at = (hour, minute = 0) => new Date(2026, 0, 12, hour, minute).toISOString();
  assert.equal(when(at(11), at(11, 30), now, "en-GB"), "12 Jan, 11:00–11:30");
  assert.equal(when(at(11), null, now, "en-GB"), "12 Jan, 11:00");
  assert.equal(when("2026-01-12T00:00:00Z", null, now, "en-GB"), "12 Jan");
  assert.equal(clock("2026-01-12"), "");
  assert.equal(when(null), "");
});

test("a day in a model's sentence is told as people do, and a time in it is left alone", () => {
  const now = new Date("2026-06-01T00:00:00");
  assert.equal(prose("On 2026-01-12 they asked by 2025-02-01.", now, "en-GB"), "On 12 Jan they asked by 1 Feb 2025.");
  assert.equal(prose("At 2026-01-12T10:00:00Z, or 12026-01-123", now, "en-GB"), "At 2026-01-12T10:00:00Z, or 12026-01-123");
});

test("an amount has its currency and a date is no code", () => {
  const fields = { currency: "eur" };
  assert.equal(valued("amount_due", 1250.5, fields, "en-GB"), "€1,250.50");
  assert.equal(valued("amount_due", 1250.5, {}, "en-GB"), 1250.5);
  assert.equal(valued("employees", 12, fields, "en-GB"), 12);
  assert.match(valued("due", "2026-01-12T00:00:00Z", {}, "en-GB"), /^12 Jan/);
  assert.equal(valued("status", "open", fields), "open");
});

test("a meeting and the call recorded of it are one row, which opens the call", () => {
  const meeting = { id: "m", channel: "meeting", title: "Dome", at: "2026-01-12T10:00:00Z" };
  const call = { ...meeting, id: "c", channel: "call", at: "2026-01-12T10:02:00Z" };
  const mail = { ...meeting, id: "e", channel: "mail" };
  for (const order of [[meeting, call, mail], [call, meeting, mail]]) {
    const rows = together(order);
    assert.deepEqual(rows.map((row) => row.id), ["c", "e"]);
    assert.deepEqual(rows.map(kindOf), ["meeting, call", "mail"]);
  }
  assert.equal(together([meeting, { ...call, at: "2026-01-13T10:00:00Z" }]).length, 2);
  assert.equal(together([call, { ...call, id: "d" }]).length, 2);
  assert.equal(kindOf({ channel: "mail", together: 11 }), "11 mails");
  const mails = [{ ...mail, title: "Re: Your offer", together: 3 }, { ...mail, id: "f", title: "RE: Fwd: your offer" }, { ...mail, id: "g", title: "Regards" }];
  assert.deepEqual(together(mails).map((row) => [row.id, kindOf(row)]), [["e", "4 mails"], ["g", "mail"]]);
  assert.equal(together([{ ...mail, title: null }, { ...mail, id: "f", title: "Re:" }]).length, 2);
});

test("addresses in a text become links, less the full stop after them", () => {
  assert.deepEqual(linked("See https://a.example/x?y=1. Or (http://www.b.example/)."), [
    { text: "See " }, { url: "https://a.example/x?y=1", text: "a.example/x?y=1" }, { text: ". Or (" },
    { url: "http://www.b.example/", text: "b.example" }, { text: ")." },
  ]);
  assert.deepEqual(linked("none"), [{ text: "none" }]);
  assert.equal(linked(`https://a.example/${"x".repeat(100)}`)[0].text.length, 58);
});

test("who took part is named once each, and the nameless are counted", () => {
  const parties = [
    { name: "Vic", person_id: "1" }, { name: "Vic Reed", person_id: "1" }, { name: null, person_id: "2", organisation: "Fund" },
    { name: null, organisation: "Fund", organisation_id: "3" }, { name: "Robo" },
  ];
  assert.deepEqual(named(parties), {
    people: [{ id: "1", name: "Vic" }, { id: "3", name: "Fund" }, { id: undefined, name: "Robo" }], others: 1,
  });
  assert.deepEqual(named([{ id: "4", name: "no name" }]), { people: [], others: 1 });
});
