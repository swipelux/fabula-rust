//! The chat completions API: OpenAI's own, and every service or local server that speaks it.

use std::time::Duration;

use fabula_core::http::{Http, Request};
use fabula_core::model::{Ask, Message, ModelClient, ModelError, Reply, ToolCall};
use fabula_core::{Error, Result, config};
use serde::Deserialize;
use serde_json::{Value, json};

use super::options;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    /// How an answer's form is asked for. `schema` where the server keeps to one, `object` where it only knows "JSON", `none`
    /// where it knows neither.
    #[serde(default)]
    json: JsonMode,
    #[serde(default = "ten_minutes")]
    timeout_seconds: u64,
    /// Sent with each request as they are: `reasoning_effort`, `temperature`.
    #[serde(default)]
    extra: serde_json::Map<String, Value>,
}

const fn ten_minutes() -> u64 {
    600
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JsonMode {
    #[default]
    Schema,
    Object,
    None,
}

pub struct OpenAi {
    http: Http,
    url: String,
    model: String,
    options: Options,
}

impl OpenAi {
    pub fn new(model: &config::Model, key: Option<String>) -> Result<Self> {
        if model.model.is_empty() {
            return Err(Error::config("models.*.model", "name the model"));
        }
        let options: Options = options(model)?;
        let mut http = Http::with_timeout(Duration::from_secs(options.timeout_seconds));
        if let Some(key) = key {
            http = http.with_header("authorization", format!("Bearer {key}"));
        }
        let url =
            model.url.as_deref().unwrap_or("https://api.openai.com/v1").trim_end_matches('/').to_owned();
        Ok(Self { http, url, model: model.model.clone(), options })
    }

    fn body(&self, ask: &Ask) -> Value {
        let mut messages = vec![json!({ "role": "system", "content": ask.system })];
        messages.extend(ask.messages.iter().map(message));
        let mut body =
            json!({ "model": self.model, "messages": messages, "max_completion_tokens": ask.most_tokens });
        if let Some(schema) = &ask.schema {
            match self.options.json {
                JsonMode::Schema => {
                    body["response_format"] = json!({ "type": "json_schema",
                        "json_schema": { "name": "answer", "strict": true, "schema": schema } });
                }
                JsonMode::Object => body["response_format"] = json!({ "type": "json_object" }),
                JsonMode::None => {}
            }
        }
        if !ask.tools.is_empty() {
            let tools = ask.tools.iter().map(|tool| {
                json!({ "type": "function",
                    "function": { "name": tool.name, "description": tool.about, "parameters": tool.schema } })
            });
            body["tools"] = tools.collect();
        }
        for (name, value) in &self.options.extra {
            body[name] = value.clone();
        }
        body
    }
}

fn message(message: &Message) -> Value {
    match message {
        Message::User(text) => json!({ "role": "user", "content": text }),
        Message::Tool { call, text } => json!({ "role": "tool", "tool_call_id": call, "content": text }),
        Message::Model { text, calls, .. } => {
            let mut said = json!({ "role": "assistant", "content": text });
            if !calls.is_empty() {
                let calls = calls.iter().map(|call| {
                    json!({ "id": call.id, "type": "function",
                        "function": { "name": call.name, "arguments": call.arguments.to_string() } })
                });
                said["tool_calls"] = calls.collect();
            }
            said
        }
    }
}

impl ModelClient for OpenAi {
    fn ask(&self, ask: &Ask) -> Result<Reply, ModelError> {
        let request = Request::post(format!("{}/chat/completions", self.url), self.body(ask));
        let answer = self.http.once(&request).map_err(|error| ModelError::Down(error.message))?;
        let body: Value = serde_json::from_str(&answer.text).unwrap_or_default();
        if !(200..300).contains(&answer.status) {
            let said = body["error"]["message"].as_str().unwrap_or("no reason given");
            let said = format!("{}: {}", answer.status, said.chars().take(300).collect::<String>());
            // A wrong key or a missing model is not the fault of the item: the work waits until it is put right.
            let ours = matches!(answer.status, 400 | 413 | 422);
            return Err(if ours { ModelError::Refused(said) } else { ModelError::Down(said) });
        }
        read(&body).ok_or_else(|| ModelError::Down("the answer has no message".into()))
    }
}

fn read(body: &Value) -> Option<Reply> {
    let choice = body["choices"].get(0)?;
    let message = choice.get("message")?;
    let calls = message["tool_calls"].as_array().into_iter().flatten().filter_map(|call| {
        let arguments = call["function"]["arguments"].as_str().unwrap_or("{}");
        Some(ToolCall {
            id: call["id"].as_str()?.to_owned(),
            name: call["function"]["name"].as_str()?.to_owned(),
            // Arguments that are no JSON reach the tool as text, and the tool says what is wrong with them.
            arguments: serde_json::from_str(arguments).unwrap_or_else(|_| arguments.into()),
        })
    });
    Some(Reply {
        text: message["content"].as_str().unwrap_or_default().to_owned(),
        calls: calls.collect(),
        kept: Value::Null,
        input_tokens: body["usage"]["prompt_tokens"].as_i64(),
        output_tokens: body["usage"]["completion_tokens"].as_i64(),
        cut: choice["finish_reason"] == "length",
    })
}
