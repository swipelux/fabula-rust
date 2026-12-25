//! Tells what someone wrote from what their mail program copied under it. The copy is shown and searched, and is never a quote of
//! the one who sent it.

use fabula_core::protocol::SegmentRole;

/// "From:" as mail programs write it above a copied message.
const FROM: &[&str] = &[
    "from",
    "von",
    "de",
    "da",
    "van",
    "от",
    "від",
    "från",
    "fra",
    "od",
    "lähettäjä",
    "kimden",
    "发件人",
    "差出人",
    "보낸 사람",
];

/// Whole lines after which everything is copied.
const CUTS: &[&str] = &[
    "original message",
    "forwarded message",
    "ursprüngliche nachricht",
    "weitergeleitete nachricht",
    "message d'origine",
    "message transféré",
    "mensaje original",
    "mensaje reenviado",
    "исходное сообщение",
    "пересылаемое сообщение",
    "begin forwarded message",
];

/// A mail's text in stretches of one role, in order.
pub fn split(text: &str) -> Vec<(SegmentRole, String)> {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let mut stretches: Vec<(SegmentRole, Vec<&str>)> = Vec::new();
    let mut role = SegmentRole::Body;
    let mut copied_from_here = false;
    let mut introduced = 0;
    for (place, line) in lines.iter().enumerate() {
        let rest = &lines[place..];
        copied_from_here = copied_from_here
            || is_cut(line)
            || is_header_block(rest)
            || (is_rule(line) && is_header_block(&rest[1..]));
        introduced = introduces(rest).max(introduced);
        copied_from_here = copied_from_here || (introduced == 0 && names_the_writer(line));
        let mark = introduced > 0 || line.trim_start().starts_with('>');
        introduced = introduced.saturating_sub(1);
        role = match role {
            _ if copied_from_here || mark => SegmentRole::Quoted,
            // After a signature only a copy can follow.
            SegmentRole::System => SegmentRole::System,
            _ if is_signature(line) => SegmentRole::System,
            // An empty line belongs to what stands before it.
            held if line.trim().is_empty() => held,
            _ => SegmentRole::Body,
        };
        match stretches.last_mut() {
            Some((held, lines)) if *held == role => lines.push(line),
            _ => stretches.push((role, vec![line])),
        }
    }
    let whole = stretches.into_iter().map(|(role, lines)| (role, lines.join("\n").trim().to_owned()));
    whole.filter(|(_, text)| !text.is_empty()).collect()
}

fn is_signature(line: &str) -> bool {
    let line = line.trim();
    matches!(line, "--" | "—") || line.starts_with("Sent from my ") || line.starts_with("Get Outlook for ")
}

fn is_cut(line: &str) -> bool {
    let bare = line.trim().trim_matches(['-', '_', ' ', ':']).to_lowercase();
    CUTS.contains(&&*bare)
}

/// A line drawn across the mail.
fn is_rule(line: &str) -> bool {
    let line = line.trim();
    line.len() >= 10 && line.chars().all(|c| matches!(c, '_' | '-'))
}

/// "On 2 January 2026, Ann wrote:", in any language: a line or two with a digit that end in a colon, right above marked lines.
/// Says how many lines it takes.
fn introduces(rest: &[&str]) -> usize {
    let mut lines = rest.iter().map(|line| line.trim());
    let Some(first) = lines.next().filter(|line| !line.is_empty()) else { return 0 };
    let (whole, taken) = if first.ends_with(':') {
        (first.to_owned(), 1)
    } else {
        match lines.next() {
            Some(second) if second.ends_with(':') => (format!("{first} {second}"), 2),
            _ => return 0,
        }
    };
    let marked = lines.find(|line| !line.is_empty()).is_some_and(|line| line.starts_with('>'));
    if marked && whole.chars().any(|c| c.is_ascii_digit()) { taken } else { 0 }
}

/// "On 2 January 2026, Ann <ann@acme.test> wrote:" above a copy with no marks: all that follows is the copy.
fn names_the_writer(line: &str) -> bool {
    let line = line.trim();
    let address = line
        .split_once('<')
        .and_then(|(_, rest)| rest.split_once('>'))
        .is_some_and(|(one, _)| one.contains('@'));
    line.ends_with(':') && address && line.chars().filter(char::is_ascii_digit).count() >= 3
}

/// The lines Outlook puts above a copy: From, Sent, To, Subject, each `Word: value`.
fn is_header_block(rest: &[&str]) -> bool {
    let label = |line: &&str| {
        let (label, value) = line.trim().split_once(':')?;
        let label = label.trim_matches(['*', ' ', '_']).to_lowercase();
        (!value.trim().is_empty() && label.chars().count() <= 20).then_some(label)
    };
    let starts = rest.first().and_then(label).is_some_and(|label| FROM.contains(&&*label));
    starts && rest.iter().filter(|line| !line.trim().is_empty()).take(3).filter_map(label).count() == 3
}

#[cfg(test)]
mod tests {
    use SegmentRole::{Body, Quoted, System};

    use super::*;

    fn roles(text: &str) -> Vec<(SegmentRole, String)> {
        split(text)
    }

    #[test]
    fn an_answer_between_the_lines_keeps_its_places() {
        let text = "Hi Ann,\n\nAm 2. Januar 2026 schrieb Ann Lee\n<ann@acme.test>:\n> When?\n\nIn May.\n> How many?\nTwo.\n-- \nVic\n+1 555";
        let found = roles(text);
        let expected = [
            (Body, "Hi Ann,"),
            (Quoted, "Am 2. Januar 2026 schrieb Ann Lee\n<ann@acme.test>:\n> When?"),
            (Body, "In May."),
            (Quoted, "> How many?"),
            (Body, "Two."),
            (System, "--\nVic\n+1 555"),
        ];
        assert_eq!(found, expected.map(|(role, text)| (role, text.to_owned())));
    }

    #[test]
    fn outlook_copies_without_a_mark() {
        let text = "Fine by me.\n\n________________________________\nFrom: Ann Lee <ann@acme.test>\nSent: Monday\nTo: Vic\nSubject: Offer\n\nWe offer 5%.";
        let found = roles(text);
        assert_eq!(found[0].0, Body);
        assert!(found[0].1.starts_with("Fine by me."));
        assert_eq!((found[1].0, found[1].1.contains("We offer 5%.")), (Quoted, true));
        let named = "Yes.\n\nOn 23 Dec 2026, at 10:00, Ann Lee <ann@acme.test> wrote:\n\nHi,\nis it?";
        assert_eq!(roles(named).iter().map(|one| one.0).collect::<Vec<_>>(), [Body, Quoted]);
        assert_eq!(roles("---------- Forwarded message ---------\nHello.")[0].0, Quoted);
    }

    #[test]
    fn a_list_someone_wrote_is_theirs() {
        for text in
            ["We need:\n- euros\n- dollars", "From: Berlin\nWe fly at 9.", "Name: Vic\nTeam: 5\nNeeds: euros"]
        {
            assert_eq!(roles(text), [(Body, text.to_owned())]);
        }
    }
}
