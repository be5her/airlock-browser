//! Anthropic's Messages.

use std::collections::BTreeMap;

use airlock_core::vault::providers::Model;
use serde_json::{Value, json};

use super::trouble::Fault;
use super::{
    Ask, Call, Image, Parts, Reader, Stop, Turn, Usage, Words, n, picture, plain_id, s, with_own,
    words,
};

/// What the model says between its steps comes in a part of its own from newer models.
const UPDATES: &str = "thinking-display-updates-2026-08-18";
/// Stands where such a part was cut off.
const CUT: &str = "This part of the response was interrupted before it finished.";

pub fn headers(official: bool) -> Vec<(&'static str, &'static str)> {
    match official {
        true => vec![
            ("anthropic-version", "2026-10-21"),
            ("anthropic-beta", UPDATES),
        ],
        // What compatible servers know.
        false => vec![("anthropic-version", "2023-06-01")],
    }
}

fn has_updates(model: &str, official: bool) -> bool {
    let new = [
        "claude-fable-5",
        "claude-opus-5-5",
        "claude-opus-5-6",
        "claude-sonnet-5-5",
        "claude-sonnet-5-6",
    ];
    official && new.iter().any(|m| model.starts_with(m))
}

fn image(i: &Image) -> Value {
    json!({ "type": "image", "source": { "type": "base64", "media_type": i.mime, "data": i.data } })
}

pub fn body(ask: &Ask<'_>, official: bool) -> Value {
    let mut messages = Vec::new();
    // The company itself drops what one of its models cannot read from another.
    let own = with_own(ask, |a| official || a.model == ask.model.id);
    for (turn, own) in own {
        let id = |id: &str| if own { id.to_string() } else { plain_id(id) };
        let (role, content) = match turn {
            Turn::Told(t) => {
                let mut c = Vec::new();
                for r in &t.results {
                    let mut parts = vec![json!({ "type": "text", "text": words(ask, r) })];
                    parts.extend(picture(ask, r).map(image));
                    c.push(json!({
                        "type": "tool_result",
                        "tool_use_id": id(&r.id),
                        "content": parts,
                        "is_error": r.failed,
                    }));
                }
                let texts = t.texts.iter().filter(|t| !t.trim().is_empty());
                c.extend(texts.map(|t| json!({ "type": "text", "text": t })));
                ("user", c)
            }
            Turn::Answer(a) if own => ("assistant", a.raw.clone()),
            Turn::Answer(a) => {
                let mut c = Vec::new();
                if !a.text.trim().is_empty() {
                    c.push(json!({ "type": "text", "text": a.text }));
                }
                c.extend(a.calls.iter().map(|k| {
                    json!({ "type": "tool_use", "id": id(&k.id), "name": k.name, "input": k.input })
                }));
                ("assistant", c)
            }
        };
        if !content.is_empty() {
            messages.push(json!({ "role": role, "content": content }));
        }
    }
    let tools: Vec<_> = ask
        .tools
        .iter()
        .map(|t| {
            let mut v =
                json!({ "name": t.name, "description": t.description, "input_schema": t.schema });
            if official {
                v["eager_input_streaming"] = true.into();
            }
            v
        })
        .collect();
    let mut body = json!({
        "model": ask.model.id,
        "max_tokens": ask.model.output.unwrap_or(32_000).min(64_000),
        "stream": true,
        "system": ask.system,
        "messages": messages,
    });
    if !tools.is_empty() {
        body["tools"] = tools.into();
    }
    if official {
        let kept = json!({ "type": "ephemeral" });
        body["system"] = json!([{ "type": "text", "text": ask.system, "cache_control": kept }]);
        body["cache_control"] = kept;
    }
    if has_updates(&ask.model.id, official) {
        body["thinking"] = json!({ "type": "adaptive", "display": "updates" });
    }
    body
}

pub struct Read {
    /// Whether what stands in the parts for thinking is meant for the user.
    updates: bool,
    blocks: BTreeMap<u64, Value>,
    inputs: BTreeMap<u64, String>,
    words: Words,
    stop: Option<String>,
    why: String,
    usage: Usage,
}

impl Read {
    pub fn new(ask: &Ask<'_>, official: bool) -> Self {
        Self {
            updates: has_updates(&ask.model.id, official),
            blocks: BTreeMap::new(),
            inputs: BTreeMap::new(),
            words: Words::default(),
            stop: None,
            why: String::new(),
            usage: Usage::default(),
        }
    }

    fn count(&mut self, u: &Value) {
        let set = |to: &mut u64, k: &str| {
            if let Some(v) = u[k].as_u64() {
                *to = v;
            }
        };
        set(&mut self.usage.input, "input_tokens");
        set(&mut self.usage.cached, "cache_read_input_tokens");
        set(&mut self.usage.written, "cache_creation_input_tokens");
        set(&mut self.usage.output, "output_tokens");
    }
}

fn append(v: &mut Value, more: &str) {
    match v {
        Value::String(s) => s.push_str(more),
        _ => *v = more.into(),
    }
}

impl Reader for Read {
    fn event(&mut self, v: &Value, say: &mut dyn FnMut(&str)) -> Result<bool, Fault> {
        let i = n(&v["index"]);
        match s(&v["type"]) {
            "message_start" => self.count(&v["message"]["usage"]),
            "content_block_start" => {
                let b = v["content_block"].clone();
                self.words.begin();
                if b["type"] == "text" {
                    self.words.add(s(&b["text"]), say);
                }
                self.blocks.insert(i, b);
            }
            "content_block_delta" => {
                let (d, updates) = (&v["delta"], self.updates);
                let Some(b) = self.blocks.get_mut(&i) else {
                    return Ok(false);
                };
                match s(&d["type"]) {
                    "text_delta" => {
                        append(&mut b["text"], s(&d["text"]));
                        self.words.add(s(&d["text"]), say);
                    }
                    "thinking_delta" => {
                        let t = s(&d["thinking"]);
                        append(&mut b["thinking"], t);
                        if updates && t.trim() != CUT {
                            self.words.add(t, say);
                        }
                    }
                    "signature_delta" => b["signature"] = d["signature"].clone(),
                    "input_json_delta" => {
                        self.inputs
                            .entry(i)
                            .or_default()
                            .push_str(s(&d["partial_json"]));
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                self.stop = v["delta"]["stop_reason"].as_str().map(str::to_string);
                self.why = s(&v["delta"]["stop_details"]["explanation"]).into();
                self.count(&v["usage"]);
            }
            "message_stop" => return Ok(true),
            "error" => return Err(Fault::of(&v["error"])),
            _ => {}
        }
        Ok(false)
    }

    fn reply(self: Box<Self>) -> Result<Parts, Fault> {
        let stop = match self.stop.as_deref() {
            Some("tool_use") => Stop::Tools,
            Some("max_tokens") => Stop::Length,
            Some("model_context_window_exceeded") => {
                return Err(Fault::new(
                    "context_length_exceeded",
                    "The conversation is too long.",
                ));
            }
            Some(k @ ("refusal" | "schema_enforcement_failed")) => {
                return Err(Fault::new(k, &self.why));
            }
            _ => Stop::Done,
        };
        let mut calls = Vec::new();
        let mut raw = Vec::new();
        for (i, mut b) in self.blocks {
            match s(&b["type"]) {
                "tool_use" => {
                    let written = match self.inputs.get(&i) {
                        Some(w) => w.clone(),
                        None => b["input"].to_string(),
                    };
                    let c = Call::new(s(&b["id"]), s(&b["name"]), &written);
                    b["input"] = c.input.clone();
                    calls.push(c);
                }
                // These are not taken back.
                "text" if s(&b["text"]).is_empty() => continue,
                _ => {}
            }
            raw.push(b);
        }
        Ok(Parts {
            text: self.words.all,
            calls,
            raw,
            stop,
            usage: self.usage,
        })
    }
}

pub fn models(v: &Value) -> Option<Vec<Model>> {
    let list = v["data"].as_array()?;
    let model = |m: &Value| {
        let id = m["id"].as_str()?.to_string();
        Some(Model {
            name: m["display_name"].as_str().unwrap_or(&id).into(),
            id,
            window: m["max_input_tokens"].as_u64().filter(|n| *n > 0),
            output: m["max_tokens"].as_u64().filter(|n| *n > 0),
            sees: m["capabilities"]["image_input"]["supported"].as_bool(),
        })
    };
    Some(list.iter().filter_map(model).collect())
}
