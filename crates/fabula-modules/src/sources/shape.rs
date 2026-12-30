//! Turns a JSON record into a document, by a description in the config. Used by every adapter that is driven by one.

use std::collections::BTreeMap;

use fabula_core::protocol::{
    AdapterError, Document, DocumentKind, Key, Organisation, Party, Segment, Timestamp,
};
use serde::Deserialize;
use serde_json::Value;

/// Where in a record each part of the document is. A place is a dotted path: `company.domain`, `emails.0`. An address,
/// a domain or a key may be several of one party's: `domains.*.domain`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    #[serde(default = "record")]
    pub kind: DocumentKind,
    pub channel: String,
    /// A template: `{name} ({stage})`.
    #[serde(default)]
    pub title: Option<String>,
    /// A template.
    #[serde(default)]
    pub url: Option<String>,
    /// The place of a date: RFC 3339, a plain day, or seconds since 1970.
    #[serde(default)]
    pub at: Option<String>,
    /// Places whose text becomes the document's.
    #[serde(default)]
    pub text: Vec<String>,
    /// A field's name, and its place.
    #[serde(default)]
    pub fields: BTreeMap<String, FieldShape>,
    #[serde(default)]
    pub parties: Vec<PartyShape>,
}

/// Where a field's value is, and what it is when the number alone would not say.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum FieldShape {
    /// Taken as it is.
    Place(String),
    /// The place of a date in any of the forms of `at`. The field is then a date as everywhere else.
    Date { date: String },
    /// The place of an amount in the smallest unit of its currency, and of the currency's code. 1250 of eur becomes 12.5.
    Money { cents: String, currency: String },
    /// The place of an amount in millionths, as some APIs give it, whatever its currency. 12500000 becomes 12.5.
    Micros { micros: String },
}

impl FieldShape {
    fn value(&self, record: &Value) -> Option<Value> {
        match self {
            Self::Place(place) => at(record, place).cloned(),
            Self::Date { date: place } => Some(date(at(record, place)?)?.to_string().into()),
            Self::Money { cents, currency } => {
                let amount = at(record, cents)?.as_f64()?;
                Some((amount / units(&text_at(record, currency)?)).into())
            }
            Self::Micros { micros } => {
                let held = at(record, micros)?;
                // A large one may be given as text, as JSON's numbers are not exact there.
                let amount = held.as_f64().or_else(|| held.as_str()?.parse().ok())?;
                Some((amount / 1_000_000.0).into())
            }
        }
    }
}

/// How many of its smallest units make one of a currency, by ISO 4217.
fn units(currency: &str) -> f64 {
    match &*currency.to_uppercase() {
        "BIF" | "CLP" | "DJF" | "GNF" | "ISK" | "JPY" | "KMF" | "KRW" | "PYG" | "RWF" | "UGX" | "VND"
        | "VUV" | "XAF" | "XOF" | "XPF" => 1.0,
        "BHD" | "IQD" | "JOD" | "KWD" | "LYD" | "OMR" | "TND" => 1_000.0,
        _ => 100.0,
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartyShape {
    /// The place of a list with one party each. Without it the record itself is about one party.
    #[serde(default)]
    pub list: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: Option<String>,
    /// More keys: their kind, and the place of the value.
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
    #[serde(default)]
    pub organisation: Option<String>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub organisation_keys: BTreeMap<String, String>,
}

const fn record() -> DocumentKind {
    DocumentKind::Record
}

/// The descriptions of the documents in a list of streams, each with its stream's name: what shapes them, and nothing of how they are
/// fetched.
pub fn documents(streams: &Value) -> Vec<(&Value, &Value)> {
    streams.as_array().into_iter().flatten().map(|one| (&one["name"], &one["document"])).collect()
}

/// What stands at a place. Null and missing are the same.
pub fn at<'a>(value: &'a Value, place: &str) -> Option<&'a Value> {
    let mut here = value;
    for step in place.split('.').filter(|step| !step.is_empty()) {
        here = match here {
            Value::Object(map) => map.get(step)?,
            Value::Array(list) => list.get(step.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    (!here.is_null()).then_some(here)
}

/// All that stands at a place in which `*` is every one of a list: `domains.*.domain`.
pub fn texts_at(value: &Value, place: &str) -> Vec<String> {
    let Some((list, rest)) = place.split_once('*') else {
        return text_at(value, place).into_iter().collect();
    };
    let list = at(value, list.trim_end_matches('.')).and_then(Value::as_array);
    list.into_iter().flatten().flat_map(|one| texts_at(one, rest.trim_start_matches('.'))).collect()
}

/// Removes what stands at a place, if anything does.
pub fn take_out(value: &mut Value, place: &str) {
    let (parent, name) = place.rsplit_once('.').unwrap_or(("", place));
    let mut here = value;
    for step in parent.split('.').filter(|step| !step.is_empty()) {
        let Some(next) = (match here {
            Value::Object(map) => map.get_mut(step),
            Value::Array(list) => step.parse::<usize>().ok().and_then(|place| list.get_mut(place)),
            _ => None,
        }) else {
            return;
        };
        here = next;
    }
    if let Value::Object(map) = here {
        map.remove(name);
    }
}

/// What stands at a place, as text. None when it is empty. Several places joined with ` + ` are one text, and an empty one of them is
/// left out: `name.first + name.last`.
pub fn text_at(value: &Value, place: &str) -> Option<String> {
    if place.contains(" + ") {
        let parts: Vec<String> = place.split(" + ").filter_map(|one| text_at(value, one.trim())).collect();
        return (!parts.is_empty()).then(|| parts.join(" "));
    }
    let text = match at(value, place)? {
        Value::String(text) => text.trim().to_owned(),
        Value::Array(list) => list.iter().filter_map(|one| text_at(one, "")).collect::<Vec<_>>().join(", "),
        Value::Object(_) | Value::Null => return None,
        other => other.to_string(),
    };
    (!text.is_empty()).then_some(text)
}

/// Fills in a template. None when any place in it is empty, so that no half-made name is shown.
pub fn fill(template: &str, value: &Value) -> Option<String> {
    let mut filled = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('{') {
        let (place, after) = after.split_once('}')?;
        filled.push_str(before);
        filled.push_str(&text_at(value, place)?);
        rest = after;
    }
    filled.push_str(rest);
    Some(filled)
}

/// A date as APIs write them.
pub fn date(value: &Value) -> Option<Timestamp> {
    match value {
        Value::Number(number) => {
            let seconds = number.as_i64()?;
            // Thirteen digits are milliseconds.
            Timestamp::from_second(if seconds > 100_000_000_000 { seconds / 1_000 } else { seconds }).ok()
        }
        Value::String(text) => {
            let text = text.trim();
            let whole = text.parse::<Timestamp>();
            let day = || format!("{}T00:00:00Z", text.get(..10)?).parse::<Timestamp>().ok();
            whole.ok().or_else(|| if text.len() == 10 { day() } else { None })
        }
        _ => None,
    }
}

impl Shape {
    pub fn document(&self, record: &Value) -> Result<Document, AdapterError> {
        let fields =
            self.fields.iter().filter_map(|(name, field)| Some((name.clone(), field.value(record)?)));
        let mut document = Document {
            kind: self.kind,
            channel: self.channel.clone(),
            title: self.title.as_ref().and_then(|title| fill(title, record)),
            url: self.url.as_ref().and_then(|url| fill(url, record)),
            at: self.at.as_ref().and_then(|place| date(at(record, place)?)),
            segments: self
                .text
                .iter()
                .filter_map(|place| text_at(record, place))
                .map(Segment::body)
                .collect(),
            fields: fields.collect(),
            ..Document::default()
        };
        for shape in &self.parties {
            match &shape.list {
                None => document.parties.extend(shape.party(record)),
                Some(list) => {
                    let found = at(record, list).and_then(Value::as_array);
                    document.parties.extend(found.into_iter().flatten().filter_map(|one| shape.party(one)));
                }
            }
        }
        let says_something = !document.segments.is_empty()
            || !document.fields.is_empty()
            || document.title.is_some()
            || !document.parties.is_empty();
        if !says_something {
            let what =
                "nothing the description names is in the record; check `document.text` and `document.fields`";
            return Err(AdapterError::permanent(what));
        }
        Ok(document)
    }
}

impl PartyShape {
    fn party(&self, record: &Value) -> Option<Party> {
        let get = |place: &Option<String>| place.as_ref().and_then(|place| text_at(record, place));
        let keys = |places: &BTreeMap<String, String>| -> Vec<Key> {
            let of = |(kind, place): (&String, &String)| {
                texts_at(record, place).into_iter().map(|value| Key::new(kind, value)).collect::<Vec<_>>()
            };
            places.iter().flat_map(of).collect()
        };
        let each = |place: &Option<String>| {
            place.as_ref().map(|place| texts_at(record, place)).unwrap_or_default().into_iter()
        };
        let mut own = keys(&self.keys);
        own.extend(each(&self.email).filter(|email| email.contains('@')).map(Key::email));
        let mut theirs = keys(&self.organisation_keys);
        theirs.extend(each(&self.domain).map(Key::domain));
        let organisation = Organisation { name: get(&self.organisation), keys: theirs };
        let organisation = Some(organisation).filter(|one| one.name.is_some() || !one.keys.is_empty());
        let party = Party {
            name: get(&self.name),
            keys: own,
            role: self.role.clone(),
            organisation,
            ..Party::default()
        };
        (party.name.is_some() || !party.keys.is_empty() || party.organisation.is_some()).then_some(party)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_record_becomes_a_document() {
        let shape: Shape = toml::from_str(
            r#"
            channel = "crm"
            title = "{name} ({stage.title})"
            at = "updated"
            fields = { stage = "stage.title", amount = "amount" }
            [[parties]]
            list = "people"
            name = "name"
            email = "emails.0"
            [[parties]]
            organisation = "company.name"
            domain = "company.site"
            "#,
        )
        .unwrap();
        let record = json!({
            "name": "Big deal", "stage": { "title": "won" }, "amount": 12, "updated": 1_767_225_600_000_i64,
            "people": [{ "name": "Vic", "emails": ["vic@fund.test"] }, { "name": null }],
            "company": { "name": "Fund", "site": "https://fund.test/" }
        });
        let document = shape.document(&record).unwrap();
        assert_eq!(document.title.as_deref(), Some("Big deal (won)"));
        assert_eq!(document.at.unwrap().to_string(), "2026-01-01T00:00:00Z");
        assert_eq!(document.fields["amount"], 12);
        assert_eq!(document.parties.len(), 2);
        assert_eq!(document.parties[0].keys, [Key::email("vic@fund.test")]);
    }

    #[test]
    fn a_date_and_an_amount_are_told_as_people_know_them() {
        let shape: Shape = toml::from_str(
            "channel = 'billing'\nfields = { due = { date = 'due' }, total = { cents = 'total', currency = 'money' } }",
        )
        .unwrap();
        let fields = |record: Value| shape.document(&record).unwrap().fields;
        let euros = fields(json!({ "due": 1_767_225_600, "total": 1250, "money": "eur" }));
        assert_eq!((&euros["due"], &euros["total"]), (&json!("2026-01-01T00:00:00Z"), &json!(12.5)));
        assert_eq!(fields(json!({ "total": 1250, "money": "JPY" }))["total"], 1250.0);
        assert_eq!(fields(json!({ "total": 1250, "money": "kwd" }))["total"], 1.25);
        assert!(
            !fields(json!({ "due": 1_767_225_600, "total": 1250 })).contains_key("total"),
            "of what money?"
        );
    }

    #[test]
    fn an_amount_in_millionths_and_a_name_in_two_places_are_told_as_people_know_them() {
        let shape: Shape = toml::from_str(
            "channel = 'crm'\ntitle = '{name.first + name.last}'\nfields = { value = { micros = 'value' } }",
        )
        .unwrap();
        let told = |record: Value| shape.document(&record).unwrap();
        let both = told(json!({ "name": { "first": "Vic", "last": "Reed" }, "value": 12_500_000 }));
        assert_eq!((both.title.as_deref(), &both.fields["value"]), (Some("Vic Reed"), &json!(12.5)));
        let one = told(json!({ "name": { "first": "", "last": "Reed" }, "value": "250000000" }));
        assert_eq!((one.title.as_deref(), &one.fields["value"]), (Some("Reed"), &json!(250.0)));
        let none = told(json!({ "name": { "first": "" }, "value": 0 }));
        assert_eq!((none.title, &none.fields["value"]), (None, &json!(0.0)));
    }

    #[test]
    fn a_description_that_fits_nothing_is_an_error_not_an_empty_document() {
        let shape: Shape = toml::from_str("channel = 'crm'\nfields = { a = 'x.y' }").unwrap();
        assert!(shape.document(&json!({ "z": 1 })).is_err());
    }
}
