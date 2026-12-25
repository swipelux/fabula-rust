//! Claude, through Anthropic's own library.

use std::time::Duration;

use anthropic::types::messages::{
    ContentBlock, EffortLevel, JsonOutputFormat, MessageCreateParams, MessageParam, OutputConfig, StopReason,
    Tool, ToolInputSchema, ToolResultBlockParam,
};
use anthropic::{ApiErrorKind, CallError, Client};
use fabula_core::model::{Ask, Message, ModelClient, ModelError, Reply, ToolCall};
use fabula_core::{Error, Result, config};
use serde::Deserialize;
use serde_json::Value;
use tokio::runtime::{Builder, Handle, Runtime};

use super::options;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    /// How hard the model thinks. Without it, the model's own default.
    effort: Option<Effort>,
    #[serde(default = "ten_minutes")]
    timeout_seconds: u64,
}

const fn ten_minutes() -> u64 {
    600
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl From<Effort> for EffortLevel {
    fn from(effort: Effort) -> Self {
        match effort {
            Effort::Low => Self::Low,
            Effort::Medium => Self::Medium,
            Effort::High => Self::High,
            Effort::Xhigh => Self::XHigh,
            Effort::Max => Self::Max,
        }
    }
}

pub struct Anthropic {
    client: Client,
    model: String,
    effort: Option<Effort>,
    /// The library is asynchronous; the pipeline is not.
    handle: Handle,
    /// Held only to be let go of at the end.
    runtime: Option<Runtime>,
}

/// A runtime waits for its threads when it ends, and tokio panics when that happens inside another one: a server that stops is inside its own.
impl Drop for Anthropic {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

impl Anthropic {
    pub fn new(model: &config::Model, key: Option<String>) -> Result<Self> {
        let options: Options = options(model)?;
        let wrong = |error: String| {
            Error::config("models.*", format!("the Claude client could not be made: {error}"))
        };
        // Without a key in the config the library looks where Anthropic's tools keep one: the environment, or a sign-in.
        let mut client =
            anthropic::ClientBuilder::from_env().timeout(Duration::from_secs(options.timeout_seconds));
        if let Some(key) = key {
            client = client.api_key(key);
        }
        if let Some(url) = &model.url {
            client = client.base_url(url);
        }
        let runtime = Builder::new_multi_thread().worker_threads(1).enable_all().build()?;
        // The client opens its connections on the runtime it is made in.
        let client = runtime.block_on(async { client.build() }).map_err(|error| wrong(error.to_string()))?;
        let name = if model.model.is_empty() { "claude-opus-5-6" } else { &model.model };
        let handle = runtime.handle().clone();
        Ok(Self { client, model: name.to_owned(), effort: options.effort, handle, runtime: Some(runtime) })
    }

    fn params(&self, ask: &Ask) -> Result<MessageCreateParams, String> {
        let messages = messages(&ask.messages)?;
        let mut params = MessageCreateParams::new(self.model.as_str(), messages, i64::from(ask.most_tokens));
        params = params.system(ask.system.as_str());
        for tool in &ask.tools {
            let schema = ToolInputSchema::try_from(tool.schema.clone()).map_err(|error| error.to_string())?;
            params = params.add_tool(Tool::new(&tool.name, schema).description(tool.about.as_str()));
        }
        // One call sets both: a second would replace the first.
        let mut output = OutputConfig::new();
        if let Some(schema) = &ask.schema {
            output = output.format(JsonOutputFormat::new(schema.clone()));
        }
        if let Some(effort) = self.effort {
            output = output.effort(EffortLevel::from(effort));
        }
        if ask.schema.is_some() || self.effort.is_some() {
            params = params.output_config(output);
        }
        Ok(params)
    }
}

fn messages(asked: &[Message]) -> Result<Vec<MessageParam>, String> {
    let mut messages = Vec::new();
    let mut results: Vec<ToolResultBlockParam> = Vec::new();
    for one in asked {
        if let Message::Tool { call, text } = one {
            results.push(ToolResultBlockParam::new(call).content(text.as_str()));
            continue;
        }
        // All results of one turn go back in one message.
        if !results.is_empty() {
            messages.push(MessageParam::user(std::mem::take(&mut results)));
        }
        messages.push(match one {
            Message::User(text) => MessageParam::user(text.as_str()),
            // The model's own answer goes back whole: its reasoning is part of it.
            Message::Model { kept, .. } => {
                MessageParam::try_from(kept.clone()).map_err(|error| error.to_string())?
            }
            Message::Tool { .. } => continue,
        });
    }
    if !results.is_empty() {
        messages.push(MessageParam::user(results));
    }
    Ok(messages)
}

impl ModelClient for Anthropic {
    fn ask(&self, ask: &Ask) -> Result<Reply, ModelError> {
        let params = self.params(ask).map_err(ModelError::Refused)?;
        let answer = self.handle.block_on(async { self.client.messages().create(&params).await });
        let mut message = answer.map_err(|error| failed(&error))?;
        match &message.stop_reason {
            Some(StopReason::Refusal) => {
                return Err(ModelError::Refused("the model declined to answer".into()));
            }
            Some(StopReason::SchemaEnforcementFailed) => {
                return Err(ModelError::Refused("the model's answer did not take the asked form".into()));
            }
            _ => {}
        }
        let cut = matches!(
            message.stop_reason,
            Some(StopReason::MaxTokens | StopReason::ModelContextWindowExceeded)
        );
        // The API takes no empty text back.
        message.content.retain(|block| !matches!(block, ContentBlock::Text(text) if text.text.is_empty()));
        let calls = message.tool_uses().filter(|_| !cut).map(|call| ToolCall {
            id: call.id.clone(),
            name: call.name.clone(),
            arguments: serde_json::to_value(&call.input).unwrap_or(Value::Null),
        });
        // After a cut a call may be half a call, so none is taken.
        let calls: Vec<ToolCall> = calls.collect();
        let usage = &message.usage;
        let cached = [usage.cache_creation_input_tokens, usage.cache_read_input_tokens]
            .into_iter()
            .flatten()
            .sum::<i64>();
        Ok(Reply {
            calls,
            text: message.text().to_string(),
            input_tokens: Some(usage.input_tokens + cached),
            output_tokens: Some(usage.output_tokens),
            cut,
            kept: serde_json::to_value(MessageParam::from(message)).unwrap_or_default(),
        })
    }
}

fn failed(error: &CallError) -> ModelError {
    match error {
        CallError::Api(told)
            if matches!(
                told.kind(),
                ApiErrorKind::BadRequest | ApiErrorKind::ContentTooLarge | ApiErrorKind::UnprocessableEntity
            ) =>
        {
            ModelError::Refused(told.to_string())
        }
        // A wrong key or a used-up balance is not the fault of the item: the work waits until it is put right.
        other => ModelError::Down(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use fabula_core::model::ToolOffer;
    use fabula_testkit::{FakeApi, Told};
    use serde_json::json;

    use super::*;

    /// An answer as the API gives one, by its public documentation.
    fn answer(content: &Value, stop: &str) -> Value {
        json!({ "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-6", "content": content,
                "stop_reason": stop, "stop_sequence": null, "usage": { "input_tokens": 10, "output_tokens": 5 } })
    }

    fn client(url: &str) -> Anthropic {
        let model = json!({ "provider": "anthropic", "url": url, "options": { "effort": "low" } });
        Anthropic::new(&serde_json::from_value(model).unwrap(), Some("test".into())).unwrap()
    }

    #[test]
    fn a_server_that_stops_lets_go_of_it() {
        let client = client("http://127.0.0.1:1");
        Runtime::new().unwrap().block_on(async move { drop(client) });
    }

    #[test]
    fn asks_for_a_form_and_an_effort_together() {
        let api = FakeApi::start(|_| {
            Told::json(&answer(&json!([{ "type": "text", "text": "{\"a\":1}" }]), "end_turn"))
        });
        let ask = Ask {
            system: "Be brief.".into(),
            messages: vec![Message::User("Hello".into())],
            schema: Some(json!({ "type": "object" })),
            most_tokens: 100,
            ..Ask::default()
        };
        let reply = client(&api.url).ask(&ask).unwrap();
        assert_eq!((reply.text.as_str(), reply.input_tokens), ("{\"a\":1}", Some(10)));
        let sent: Value = serde_json::from_str(&api.asked()[0].body).unwrap();
        assert_eq!(sent["output_config"]["effort"], "low");
        assert_eq!(sent["output_config"]["format"]["type"], "json_schema");
        assert_eq!(sent["model"], "claude-opus-5-6");
    }

    #[test]
    fn a_talk_with_tools_goes_back_whole_with_all_results_in_one_message() {
        let calls = json!([
            { "type": "thinking", "thinking": "", "signature": "sig" },
            { "type": "tool_use", "id": "t1", "name": "find", "input": { "name": "a" } },
            { "type": "tool_use", "id": "t2", "name": "find", "input": { "name": "b" } }
        ]);
        let api = FakeApi::start(move |_| Told::json(&answer(&calls, "tool_use")));
        let client = client(&api.url);
        let tool =
            ToolOffer { name: "find".into(), about: "Finds".into(), schema: json!({ "type": "object" }) };
        let mut ask = Ask {
            messages: vec![Message::User("Who?".into())],
            tools: vec![tool],
            most_tokens: 100,
            ..Ask::default()
        };
        let reply = client.ask(&ask).unwrap();
        assert_eq!(reply.calls.len(), 2);
        ask.messages.push(Message::Model { text: reply.text, calls: reply.calls, kept: reply.kept });
        ask.messages.push(Message::Tool { call: "t1".into(), text: "one".into() });
        ask.messages.push(Message::Tool { call: "t2".into(), text: "two".into() });
        client.ask(&ask).unwrap();
        let sent: Value = serde_json::from_str(&api.asked()[1].body).unwrap();
        let messages = sent["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[1]["content"][0]["signature"], "sig", "the reasoning goes back unchanged");
        assert_eq!(messages[2]["content"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn a_refusal_is_not_an_answer_and_a_wrong_key_is_not_the_items_fault() {
        let api = FakeApi::start(|_| Told::json(&answer(&json!([]), "refusal")));
        let ask = Ask { messages: vec![Message::User("x".into())], most_tokens: 10, ..Ask::default() };
        assert!(matches!(client(&api.url).ask(&ask), Err(ModelError::Refused(_))));
        let locked = FakeApi::start(|_| {
            let error =
                json!({ "type": "error", "error": { "type": "authentication_error", "message": "no" } });
            Told { status: 401, ..Told::json(&error) }
        });
        assert!(matches!(client(&locked.url).ask(&ask), Err(ModelError::Down(_))));
    }
}
