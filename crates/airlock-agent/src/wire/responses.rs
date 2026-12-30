//! OpenAI's Responses.

use airlock_core::vault::providers::Model;
use serde_json::{Value, json};

use super::trouble::Fault;
use super::{
    Ask, Call, Parts, Reader, Stop, Turn, Usage, Words, n, picture, plain_id, s, with_own, words,
};
use crate::price;

pub fn body(ask: &Ask<'_>, official: bool) -> Value {
    let mut input = Vec::new();
    for (turn, own) in with_own(ask, |a| a.model == ask.model.id) {
        let id = |id: &str| if own { id.to_string() } else { plain_id(id) };
        match turn {
            Turn::Told(t) => {
                for r in &t.results {
                    let text = match r.failed {
                        true => format!("Error: {}", words(ask, r)),
                        false => words(ask, r),
                    };
                    let output = match picture(ask, r) {
                        Some(i) => json!([
                            { "type": "input_text", "text": text },
                            { "type": "input_image", "image_url": format!("data:{};base64,{}", i.mime, i.data) },
                        ]),
                        None => text.into(),
                    };
                    input.push(json!({ "type": "function_call_output", "call_id": id(&r.id), "output": output }));
                }
                let texts: Vec<_> = t
                    .texts
                    .iter()
                    .map(|t| json!({ "type": "input_text", "text": t }))
                    .collect();
                if !texts.is_empty() {
                    input.push(json!({ "type": "message", "role": "user", "content": texts }));
                }
            }
            Turn::Answer(a) if own => input.extend(a.raw.iter().cloned()),
            Turn::Answer(a) => {
                if !a.text.trim().is_empty() {
                    input.push(json!({ "role": "assistant", "content": a.text }));
                }
                input.extend(a.calls.iter().map(|c| {
                    json!({ "type": "function_call", "call_id": id(&c.id), "name": c.name, "arguments": c.input.to_string() })
                }));
            }
        }
    }
    let tools: Vec<_> = ask
        .tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "name": t.name,
                "description": t.description,
                "parameters": t.schema,
                // It would have to name every field, also those that are left out.
                "strict": false,
            })
        })
        .collect();
    let mut body = json!({
        "model": ask.model.id,
        "instructions": ask.system,
        "input": input,
        "stream": true,
        // Nothing is to stay there. What the model thought comes back to us, sealed.
        "store": false,
        "include": ["reasoning.encrypted_content"],
    });
    if !tools.is_empty() {
        body["tools"] = tools.into();
    }
    if official {
        body["prompt_cache_key"] = ask.about.into();
    }
    body
}

#[derive(Default)]
pub struct Read {
    items: Vec<Value>,
    words: Words,
    length: bool,
    usage: Usage,
}

impl Reader for Read {
    fn event(&mut self, v: &Value, say: &mut dyn FnMut(&str)) -> Result<bool, Fault> {
        match s(&v["type"]) {
            "response.output_item.added" => self.words.begin(),
            "response.output_text.delta" | "response.refusal.delta" => {
                self.words.add(s(&v["delta"]), say);
            }
            "response.output_item.done" => self.items.push(v["item"].clone()),
            "response.failed" => return Err(Fault::of(&v["response"]["error"])),
            "error" => {
                return Err(Fault::of(if v["error"].is_object() {
                    &v["error"]
                } else {
                    v
                }));
            }
            k @ ("response.completed" | "response.incomplete") => {
                let r = &v["response"];
                let u = &r["usage"];
                let cached = n(&u["input_tokens_details"]["cached_tokens"]);
                let written = n(&u["input_tokens_details"]["cache_write_tokens"]);
                self.usage = Usage {
                    input: n(&u["input_tokens"]).saturating_sub(cached + written),
                    cached,
                    written,
                    output: n(&u["output_tokens"]),
                };
                if k == "response.incomplete" {
                    let why = s(&r["incomplete_details"]["reason"]);
                    if why != "max_output_tokens" {
                        return Err(Fault::new(why, ""));
                    }
                    self.length = true;
                }
                if self.items.is_empty() {
                    self.items = r["output"].as_array().cloned().unwrap_or_default();
                }
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    fn reply(self: Box<Self>) -> Result<Parts, Fault> {
        let mut calls = Vec::new();
        let mut raw = self.items;
        for i in &mut raw {
            if i["type"] == "function_call" {
                let c = Call::new(s(&i["call_id"]), s(&i["name"]), s(&i["arguments"]));
                if c.broken.is_some() {
                    i["arguments"] = c.input.to_string().into();
                }
                calls.push(c);
            }
        }
        Ok(Parts {
            text: self.words.all,
            calls,
            raw,
            stop: if self.length {
                Stop::Length
            } else {
                Stop::Done
            },
            usage: self.usage,
        })
    }
}

/// Also for Chat Completions, whose servers say more about their models or less.
pub fn models(v: &Value, official: bool) -> Option<Vec<Model>> {
    let list = v["data"].as_array().or(v.as_array())?;
    let mut list: Vec<_> = list.iter().filter(|m| m["id"].is_string()).collect();
    if official {
        // It lists all it has, and does not say what for.
        let other = [
            "audio",
            "realtime",
            "image",
            "tts",
            "transcribe",
            "translate",
            "search",
            "instruct",
            "live",
        ];
        list.retain(|m| {
            let id = s(&m["id"]);
            let o = id
                .strip_prefix('o')
                .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()));
            (id.starts_with("gpt-") || o) && !other.iter().any(|x| id.contains(x))
        });
        list.sort_by_key(|m| std::cmp::Reverse(n(&m["created"])));
    }
    let model = |m: &&Value| {
        let id = s(&m["id"]).to_string();
        let known = price::known(&id).filter(|_| official);
        let window = [
            "context_length",
            "context_window",
            "max_model_len",
            "max_context_length",
        ]
        .iter()
        .find_map(|k| m[k].as_u64())
        .or(m["meta"]["n_ctx"].as_u64());
        let inputs = m["architecture"]["input_modalities"].as_array();
        Model {
            name: match known {
                Some(k) => k.name.into(),
                None => m["name"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .unwrap_or(&id)
                    .into(),
            },
            window: window.or(known.and_then(|k| k.window)).filter(|n| *n > 0),
            output: known.and_then(|k| k.output),
            sees: inputs.map(|i| i.iter().any(|x| x == "image")),
            id,
        }
    };
    Some(list.iter().map(model).collect())
}
