//! Google's Interactions.

use std::collections::BTreeMap;

use airlock_core::vault::providers::Model;
use serde_json::{Value, json};

use super::trouble::Fault;
use super::{
    Ask, Call, Parts, Reader, Stop, Turn, Usage, Words, n, picture, plain_id, s, with_own, words,
};

pub fn body(ask: &Ask<'_>) -> Value {
    let mut input = Vec::new();
    // What a model thought is to be sent back also to another one.
    for (turn, own) in with_own(ask, |_| true) {
        let id = |id: &str| if own { id.to_string() } else { plain_id(id) };
        match turn {
            Turn::Told(t) => {
                for r in &t.results {
                    let mut parts = vec![json!({ "type": "text", "text": words(ask, r) })];
                    let image = |i: &super::Image| json!({ "type": "image", "mime_type": i.mime, "data": i.data });
                    parts.extend(picture(ask, r).map(image));
                    input.push(json!({
                        "type": "function_result",
                        "call_id": id(&r.id),
                        "name": r.name,
                        "result": parts,
                        "is_error": r.failed,
                    }));
                }
                let texts: Vec<_> = t
                    .texts
                    .iter()
                    .map(|t| json!({ "type": "text", "text": t }))
                    .collect();
                if !texts.is_empty() {
                    input.push(json!({ "type": "user_input", "content": texts }));
                }
            }
            Turn::Answer(a) if own => input.extend(a.raw.iter().cloned()),
            Turn::Answer(a) => {
                if !a.text.trim().is_empty() {
                    input.push(json!({ "type": "model_output", "content": [{ "type": "text", "text": a.text }] }));
                }
                input.extend(a.calls.iter().map(|c| {
                    json!({ "type": "function_call", "id": id(&c.id), "name": c.name, "arguments": c.input })
                }));
            }
        }
    }
    let tools: Vec<_> = ask
        .tools
        .iter()
        .map(|t| json!({ "type": "function", "name": t.name, "description": t.description, "parameters": t.schema }))
        .collect();
    let mut body = json!({
        "model": ask.model.id,
        "system_instruction": ask.system,
        "input": input,
        "stream": true,
        // Nothing is to stay there.
        "store": false,
    });
    if !tools.is_empty() {
        body["tools"] = tools.into();
    }
    body
}

#[derive(Default)]
pub struct Read {
    steps: BTreeMap<u64, Value>,
    arguments: BTreeMap<u64, String>,
    words: Words,
    status: String,
    usage: Usage,
}

/// Adds text to the last part of a list if that is text, too.
fn append(list: &mut Value, text: &str) {
    if !list.is_array() {
        *list = json!([]);
    }
    let list = list.as_array_mut().expect("made one above");
    if let Some(Value::String(t)) = list.last_mut().and_then(|l| l.get_mut("text")) {
        t.push_str(text);
    } else {
        list.push(json!({ "type": "text", "text": text }));
    }
}

impl Reader for Read {
    fn event(&mut self, v: &Value, say: &mut dyn FnMut(&str)) -> Result<bool, Fault> {
        let i = n(&v["index"]);
        let interaction = &v["interaction"];
        match s(&v["event_type"]) {
            "step.start" => {
                let step = v["step"].clone();
                self.words.begin();
                if step["type"] == "model_output" {
                    for c in step["content"].as_array().into_iter().flatten() {
                        self.words.add(s(&c["text"]), say);
                    }
                }
                self.steps.insert(i, step);
            }
            "step.delta" => {
                let d = &v["delta"];
                let Some(step) = self.steps.get_mut(&i) else {
                    return Ok(false);
                };
                match s(&d["type"]) {
                    "text" => {
                        append(&mut step["content"], s(&d["text"]));
                        self.words.add(s(&d["text"]), say);
                    }
                    "arguments_delta" => {
                        self.arguments
                            .entry(i)
                            .or_default()
                            .push_str(s(&d["arguments"]));
                    }
                    "thought_signature" => step["signature"] = d["signature"].clone(),
                    "thought_summary" => append(&mut step["summary"], s(&d["content"]["text"])),
                    _ => {}
                }
            }
            "error" => return Err(Fault::of(&v["error"])),
            "interaction.completed" => {
                let u = &interaction["usage"];
                let cached = n(&u["total_cached_tokens"]);
                self.usage = Usage {
                    input: n(&u["total_input_tokens"]).saturating_sub(cached),
                    cached,
                    written: 0,
                    output: n(&u["total_output_tokens"]) + n(&u["total_thought_tokens"]),
                };
                self.status = s(&interaction["status"]).into();
                if matches!(&*self.status, "failed" | "cancelled") {
                    return Err(Fault::of(&interaction["error"]));
                }
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn reply(self: Box<Self>) -> Result<Parts, Fault> {
        let mut calls = Vec::new();
        let mut raw = Vec::new();
        for (i, mut step) in self.steps {
            if step["type"] == "function_call" {
                let written = match self.arguments.get(&i) {
                    Some(a) => a.clone(),
                    None => step["arguments"].to_string(),
                };
                let c = Call::new(s(&step["id"]), s(&step["name"]), &written);
                step["arguments"] = c.input.clone();
                calls.push(c);
            }
            // One without any words is not taken back.
            if step["type"] == "model_output"
                && step["content"].as_array().is_none_or(Vec::is_empty)
            {
                continue;
            }
            raw.push(step);
        }
        Ok(Parts {
            text: self.words.all,
            calls,
            raw,
            stop: match &*self.status {
                "requires_action" => Stop::Tools,
                "incomplete" => Stop::Length,
                _ => Stop::Done,
            },
            usage: self.usage,
        })
    }
}

pub fn models(v: &Value) -> Option<Vec<Model>> {
    let list = v["models"].as_array()?;
    // These speak, draw or only compare.
    let other = [
        "tts",
        "image",
        "audio",
        "embedding",
        "live",
        "imagen",
        "veo",
        "lyria",
        "aqa",
        "robotics",
        "translate",
    ];
    let model = |m: &Value| {
        let id = m["name"]
            .as_str()?
            .trim_start_matches("models/")
            .to_string();
        let methods = m["supportedGenerationMethods"].as_array();
        let writes = methods.is_none_or(|l| {
            l.iter()
                .any(|x| x == "generateContent" || x == "createInteraction")
        });
        let fits = writes && !other.iter().any(|o| id.contains(o));
        fits.then(|| Model {
            name: m["displayName"].as_str().unwrap_or(&id).into(),
            id,
            window: m["inputTokenLimit"].as_u64(),
            output: m["outputTokenLimit"].as_u64(),
            sees: None,
        })
    };
    Some(list.iter().filter_map(model).collect())
}
