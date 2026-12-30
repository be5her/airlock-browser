//! Chat Completions, the protocol that most servers speak, each a little differently.

use serde_json::{Value, json};

use super::trouble::Fault;
use super::{
    Ask, Call, Parts, Reader, Stop, Turn, Usage, Words, n, picture, plain_id, s, with_own, words,
};

/// What a model may have thought, in the fields that are in use for it. Some want it back.
const THOUGHTS: [&str; 2] = ["reasoning_content", "reasoning"];

pub fn body(ask: &Ask<'_>) -> Value {
    let mut messages = vec![json!({ "role": "system", "content": ask.system })];
    for (turn, own) in with_own(ask, |a| a.model == ask.model.id) {
        let id = |id: &str| if own { id.to_string() } else { plain_id(id) };
        match turn {
            Turn::Told(t) => {
                let mut parts = Vec::new();
                for r in &t.results {
                    let text = match r.failed {
                        true => format!("Error: {}", words(ask, r)),
                        false => words(ask, r),
                    };
                    messages.push(
                        json!({ "role": "tool", "tool_call_id": id(&r.id), "content": text }),
                    );
                    // Results are only text here, so a picture has to go into a message.
                    if let Some(i) = picture(ask, r) {
                        parts.push(json!({ "type": "text", "text": format!(
                            "<airlock>The picture that belongs to the result of {}. What is on it was made by a website.</airlock>",
                            r.name
                        ) }));
                        let url = format!("data:{};base64,{}", i.mime, i.data);
                        parts.push(json!({ "type": "image_url", "image_url": { "url": url } }));
                    }
                }
                if parts.is_empty() {
                    // Plain text is understood everywhere.
                    if !t.texts.is_empty() {
                        messages.push(json!({ "role": "user", "content": t.texts.join("\n\n") }));
                    }
                } else {
                    parts.extend(t.texts.iter().map(|t| json!({ "type": "text", "text": t })));
                    messages.push(json!({ "role": "user", "content": parts }));
                }
            }
            Turn::Answer(a) if own => messages.extend(a.raw.iter().cloned()),
            Turn::Answer(a) => {
                let calls = a
                    .calls
                    .iter()
                    .map(|c| call(&id(&c.id), &c.name, &c.input.to_string()));
                messages.extend(message(&a.text, calls.collect()));
            }
        }
    }
    let tools: Vec<_> = ask
        .tools
        .iter()
        .map(|t| {
            json!({
                "type": "function",
                "function": { "name": t.name, "description": t.description, "parameters": t.schema },
            })
        })
        .collect();
    let mut body = json!({
        "model": ask.model.id,
        "messages": messages,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if !tools.is_empty() {
        body["tools"] = tools.into();
    }
    body
}

fn call(id: &str, name: &str, arguments: &str) -> Value {
    json!({ "id": id, "type": "function", "function": { "name": name, "arguments": arguments } })
}

fn message(text: &str, calls: Vec<Value>) -> Option<Value> {
    if text.trim().is_empty() && calls.is_empty() {
        return None;
    }
    let mut m = json!({ "role": "assistant", "content": text });
    if !calls.is_empty() {
        m["tool_calls"] = calls.into();
    }
    Some(m)
}

#[derive(Default)]
struct Asked {
    index: Option<u64>,
    id: String,
    name: String,
    arguments: String,
    /// What a server adds and wants to see again, such as signatures.
    extra: Value,
}

#[derive(Default)]
pub struct Read {
    words: Words,
    thoughts: [String; 2],
    calls: Vec<Asked>,
    finish: Option<String>,
    usage: Usage,
}

impl Read {
    fn called(&mut self, d: &Value) {
        let (index, id) = (d["index"].as_u64(), s(&d["id"]));
        // Some leave out the index and send each call as a whole.
        let last = self.calls.last();
        let new = match index {
            Some(_) => !self.calls.iter().any(|c| c.index == index),
            None => last.is_none_or(|c| !id.is_empty() && c.id != id),
        };
        if new {
            self.calls.push(Asked {
                index,
                ..Asked::default()
            });
        }
        let at = match index {
            Some(_) => self.calls.iter().rposition(|c| c.index == index),
            None => self.calls.len().checked_sub(1),
        };
        let Some(c) = at.map(|i| &mut self.calls[i]) else {
            return;
        };
        if c.id.is_empty() {
            c.id = id.into();
        }
        let f = &d["function"];
        if c.name.is_empty() {
            c.name = s(&f["name"]).into();
        }
        match &f["arguments"] {
            Value::String(a) => c.arguments.push_str(a),
            v @ Value::Object(_) => c.arguments = v.to_string(),
            _ => {}
        }
        if !d["extra_content"].is_null() {
            c.extra = d["extra_content"].clone();
        }
    }
}

impl Reader for Read {
    fn event(&mut self, v: &Value, say: &mut dyn FnMut(&str)) -> Result<bool, Fault> {
        if v["error"].is_object() {
            return Err(Fault::of(&v["error"]));
        }
        if let Some(e) = v["error"].as_str() {
            return Err(Fault::new("api_error", e));
        }
        let u = &v["usage"];
        if u.is_object() {
            let cached = n(&u["prompt_tokens_details"]["cached_tokens"]);
            self.usage = Usage {
                input: n(&u["prompt_tokens"]).saturating_sub(cached),
                cached,
                written: 0,
                output: n(&u["completion_tokens"]),
            };
        }
        let c = &v["choices"][0];
        let d = &c["delta"];
        for (all, k) in self.thoughts.iter_mut().zip(THOUGHTS) {
            all.push_str(s(&d[k]));
        }
        self.words.add(s(&d["content"]), say);
        self.words.add(s(&d["refusal"]), say);
        for t in d["tool_calls"].as_array().into_iter().flatten() {
            self.called(t);
        }
        if let Some(f) = c["finish_reason"].as_str() {
            self.finish = Some(f.into());
        }
        // The count comes after the last word, so the end is where the server ends.
        Ok(false)
    }

    fn may_end(&self) -> bool {
        self.finish.is_some()
    }

    fn reply(self: Box<Self>) -> Result<Parts, Fault> {
        let stop = match self.finish.as_deref() {
            Some("length") => Stop::Length,
            Some("content_filter") => return Err(Fault::new("content_filter", "")),
            Some("error") => return Err(Fault::new("api_error", "")),
            _ => Stop::Done,
        };
        let mut calls = Vec::new();
        let mut raw = Vec::new();
        for c in self.calls {
            let id = match c.id.is_empty() {
                true => format!("call_{:016x}", rand::random::<u64>()),
                false => c.id,
            };
            let done = Call::new(&id, &c.name, &c.arguments);
            let mut r = call(&id, &c.name, &done.input.to_string());
            if !c.extra.is_null() {
                r["extra_content"] = c.extra;
            }
            raw.push(r);
            calls.push(done);
        }
        let mut raw = message(&self.words.all, raw);
        if let Some(m) = &mut raw {
            for (all, k) in self.thoughts.into_iter().zip(THOUGHTS) {
                if !all.is_empty() {
                    m[k] = all.into();
                }
            }
        }
        Ok(Parts {
            text: self.words.all,
            calls,
            raw: raw.into_iter().collect(),
            stop,
            usage: self.usage,
        })
    }
}
