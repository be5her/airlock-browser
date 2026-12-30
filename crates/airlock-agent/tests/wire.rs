//! The protocols of AI providers, against a provider on this computer.

mod fake;

use std::sync::Arc;
use std::time::Duration;

use airlock_agent::wire::{
    Answer, Ask, Call, Client, Endpoint, Image, Kind, Reply, Stop, Told, Tool, ToolResult, Trouble,
    Turn, Usage,
};
use airlock_core::vault::providers::{Model, Wire};
use fake::{Fake, KEY, Req};
use serde_json::{Value, json};

const ALL: [Wire; 4] = [
    Wire::Anthropic,
    Wire::Responses,
    Wire::Interactions,
    Wire::Chat,
];

fn model(id: &str, sees: Option<bool>) -> Model {
    Model {
        id: id.into(),
        name: id.into(),
        window: None,
        output: None,
        sees,
    }
}

fn endpoint(f: &Fake, wire: Wire) -> Endpoint {
    Endpoint {
        wire,
        url: f.url.clone(),
        key: Some(KEY.to_string().into()),
    }
}

fn task() -> Turn {
    Turn::Told(Told {
        results: vec![],
        texts: vec!["Find it".into(), "<airlock>Note</airlock>".into()],
    })
}

fn result(id: &str, image: bool) -> Turn {
    let image = image.then(|| Image {
        mime: "image/png".into(),
        data: "UElD".into(),
    });
    let r = ToolResult {
        id: id.into(),
        name: "act".into(),
        text: "PAGE".into(),
        image,
        failed: false,
    };
    Turn::Told(Told {
        results: vec![r],
        texts: vec!["Hurry".into()],
    })
}

async fn ask(
    f: &Fake,
    wire: Wire,
    m: &Model,
    turns: &[Turn],
    serve: impl FnOnce(Req),
) -> (Result<Reply, Trouble>, String) {
    let client = Client::hasty(Duration::from_secs(20));
    let e = endpoint(f, wire);
    let tools = [Tool {
        name: "act".into(),
        description: "Do it".into(),
        schema: json!({ "type": "object" }),
    }];
    let turns: Vec<_> = turns.iter().cloned().map(Arc::new).collect();
    let ask = Ask {
        provider: "p1",
        model: m,
        system: "SYSTEM",
        tools: &tools,
        turns: &turns,
        about: "talk",
    };
    let mut said = String::new();
    let mut say = |t: &str| said.push_str(t);
    let (r, ()) = tokio::join!(client.ask(&e, &ask, &mut say), async {
        serve(f.next().await)
    });
    (r, said)
}

/// The same answer in each protocol: "Hello there", then a call.
fn hello(wire: Wire) -> Vec<Value> {
    match wire {
        Wire::Anthropic => {
            let mut e = fake::answer("Hello there", &[("c.1", "act", json!({ "x": 1 }))]);
            // What it thought, which only it can read.
            for v in &mut e {
                if let Some(i) = v["index"].as_u64() {
                    v["index"] = (i + 1).into();
                }
            }
            e.insert(1, json!({ "type": "content_block_start", "index": 0, "content_block": { "type": "thinking", "thinking": "", "signature": "" } }));
            e.insert(2, json!({ "type": "content_block_delta", "index": 0, "delta": { "type": "signature_delta", "signature": "SEALED" } }));
            e
        }
        Wire::Responses => {
            let call = json!({ "type": "function_call", "id": "fc_1", "call_id": "c.1", "name": "act", "arguments": "{\"x\":1}" });
            let text = json!({ "type": "message", "role": "assistant", "phase": "commentary", "content": [{ "type": "output_text", "text": "Hello there" }] });
            vec![
                json!({ "type": "response.created", "response": {} }),
                json!({ "type": "response.output_item.done", "item": { "type": "reasoning", "encrypted_content": "SEALED" } }),
                json!({ "type": "response.output_item.added", "item": { "type": "message" } }),
                json!({ "type": "response.output_text.delta", "delta": "Hello " }),
                json!({ "type": "response.output_text.delta", "delta": "there" }),
                json!({ "type": "response.output_item.done", "item": text }),
                json!({ "type": "response.function_call_arguments.delta", "delta": "{" }),
                json!({ "type": "response.output_item.done", "item": call }),
                json!({ "type": "response.completed", "response": { "usage": {
                    "input_tokens": 1110, "input_tokens_details": { "cached_tokens": 1000, "cache_write_tokens": 10 }, "output_tokens": 20,
                } } }),
            ]
        }
        Wire::Interactions => vec![
            json!({ "event_type": "interaction.created", "interaction": { "status": "in_progress" } }),
            json!({ "event_type": "step.start", "index": 0, "step": { "type": "thought" } }),
            json!({ "event_type": "step.delta", "index": 0, "delta": { "type": "thought_signature", "signature": "SEALED" } }),
            json!({ "event_type": "step.stop", "index": 0 }),
            json!({ "event_type": "step.start", "index": 1, "step": { "type": "model_output" } }),
            json!({ "event_type": "step.delta", "index": 1, "delta": { "type": "text", "text": "Hello " } }),
            json!({ "event_type": "step.delta", "index": 1, "delta": { "type": "text", "text": "there" } }),
            json!({ "event_type": "step.start", "index": 2, "step": { "type": "function_call", "id": "c.1", "name": "act", "arguments": {} } }),
            json!({ "event_type": "step.delta", "index": 2, "delta": { "type": "arguments_delta", "arguments": "{\"x\"" } }),
            json!({ "event_type": "step.delta", "index": 2, "delta": { "type": "arguments_delta", "arguments": ":1}" } }),
            json!({ "event_type": "interaction.completed", "interaction": { "status": "requires_action", "usage": {
                "total_input_tokens": 1110, "total_cached_tokens": 1000, "total_output_tokens": 15, "total_thought_tokens": 5,
            } } }),
        ],
        Wire::Chat => {
            let d = |d: Value| json!({ "choices": [{ "index": 0, "delta": d }] });
            vec![
                d(json!({ "role": "assistant", "content": "", "reasoning_content": "SEALED" })),
                d(json!({ "content": "Hello " })),
                d(json!({ "content": "there" })),
                d(
                    json!({ "tool_calls": [{ "index": 0, "id": "c.1", "function": { "name": "act", "arguments": "" } }] }),
                ),
                d(
                    json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "{\"x\":" } }] }),
                ),
                d(json!({ "tool_calls": [{ "index": 0, "function": { "arguments": "1}" } }] })),
                json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }] }),
                json!({ "choices": [], "usage": { "prompt_tokens": 1110, "prompt_tokens_details": { "cached_tokens": 1000 }, "completion_tokens": 20 } }),
            ]
        }
    }
}

#[tokio::test]
async fn every_protocol_gives_the_same_answer_and_gets_its_own_words_back() {
    let f = Fake::start().await;
    for wire in ALL {
        let m = model("m1", Some(true));
        let first = [task()];
        let (r, said) = ask(&f, wire, &m, &first, |r| {
            let sent = r.body.to_string();
            for part in [
                "SYSTEM",
                "Find it",
                "<airlock>Note</airlock>",
                "Do it",
                "\"stream\":true",
            ] {
                assert!(sent.contains(part), "{wire:?}: {sent}");
            }
            assert!(!sent.contains(KEY) && r.headers.contains(KEY));
            assert!(!r.headers.contains('@'), "{}", r.headers);
            if matches!(wire, Wire::Responses | Wire::Interactions) {
                assert_eq!(r.body["store"], false);
            }
            r.stream(&hello(wire));
        })
        .await;
        let r = r.unwrap();
        assert_eq!(
            (said.as_str(), r.answer.text.as_str()),
            ("Hello there", "Hello there"),
            "{wire:?}"
        );
        assert_eq!(r.stop, Stop::Tools, "{wire:?}");
        let [
            Call {
                id,
                name,
                input,
                broken: None,
            },
        ] = &r.answer.calls[..]
        else {
            panic!("{wire:?}: {:?}", r.answer.calls)
        };
        assert_eq!(
            (id.as_str(), name.as_str(), input),
            ("c.1", "act", &json!({ "x": 1 }))
        );
        let known = match wire {
            Wire::Anthropic | Wire::Responses => Usage {
                input: 100,
                cached: 1000,
                written: 10,
                output: 20,
            },
            _ => Usage {
                input: 110,
                cached: 1000,
                written: 0,
                output: 20,
            },
        };
        assert_eq!(r.usage, known, "{wire:?}");

        // Its own words go back as they were, sealed thoughts included.
        let raw = r.answer.raw.clone();
        let turns = [task(), Turn::Answer(r.answer), result("c.1", true)];
        let same = |r: &Req, whole: bool| {
            let sent = r.body.to_string();
            assert!(
                sent.contains("PAGE") && sent.contains("UElD") && sent.contains("Hurry"),
                "{sent}"
            );
            let all = raw.iter().all(|x| sent.contains(&x.to_string()));
            assert_eq!(all, whole, "{wire:?}: {sent}");
            assert_eq!(sent.contains("SEALED"), whole);
            assert_eq!(sent.contains("c.1"), whole, "{sent}");
        };
        let done = ask(&f, wire, &m, &turns, |r| {
            same(&r, true);
            r.stream(&hello(wire));
        });
        done.await.0.unwrap();
        // Another provider gets the same in a form that it knows.
        for other in ALL {
            let mut turns = turns.clone();
            if let Turn::Answer(a) = &mut turns[1] {
                a.provider = "elsewhere".into();
            }
            let m2 = model("m2", None);
            let done = ask(&f, other, &m2, &turns, |r| {
                assert!(r.body.to_string().contains("Hello there"));
                same(&r, false);
                r.stream(&hello(other));
            });
            done.await.0.unwrap();
        }
        // One that cannot see is told so, instead of being sent a picture.
        let m = model("m1", Some(false));
        let blind = ask(&f, wire, &m, &turns, |r| {
            let sent = r.body.to_string();
            assert!(
                !sent.contains("UElD") && sent.contains("cannot see"),
                "{sent}"
            );
            r.stream(&hello(wire));
        });
        blind.await.0.unwrap();
    }
}

#[tokio::test]
async fn an_answer_that_breaks_off_does_not_count() {
    let f = Fake::start().await;
    for wire in ALL {
        let all = hello(wire);
        // Wherever it breaks. The count at the end is not part of the answer.
        let whole = all.len() - if wire == Wire::Chat { 2 } else { 1 };
        for n in 0..=whole {
            for cut in [true, false] {
                let (r, _) = ask(&f, wire, &model("m", None), &[task()], |r| {
                    r.begin();
                    all[..n].iter().for_each(|e| r.event(e));
                    if !cut {
                        r.end();
                    }
                })
                .await;
                if n == whole && wire == Wire::Chat && !cut {
                    continue;
                }
                let t = r.map(|r| r.answer).unwrap_err();
                assert_eq!(
                    (t.kind, t.passing),
                    (Kind::Unreachable, true),
                    "{wire:?} {n}: {t:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn trouble_is_told_apart_and_never_repeats_the_key() {
    let f = Fake::start().await;
    let one = |status: u16, body: Value| (status, body.to_string());
    let e =
        |t: &str, c: &str, m: String| json!({ "error": { "type": t, "code": c, "message": m } });
    for (kind, passing, (status, body)) in [
        (
            Kind::KeyRefused,
            false,
            one(
                401,
                e(
                    "authentication_error",
                    "invalid_api_key",
                    format!("wrong key {KEY}"),
                ),
            ),
        ),
        (
            Kind::NoCredit,
            false,
            one(
                400,
                e(
                    "invalid_request_error",
                    "",
                    "Your credit balance is too low".into(),
                ),
            ),
        ),
        (
            Kind::NoCredit,
            false,
            one(
                429,
                e(
                    "insufficient_quota",
                    "credit_balance_exhausted",
                    "pay".into(),
                ),
            ),
        ),
        (
            Kind::Limit,
            true,
            one(429, e("rate_limit_error", "", "slow".into())),
        ),
        (
            Kind::Overloaded,
            true,
            one(529, e("overloaded_error", "", "busy".into())),
        ),
        (
            Kind::ModelGone,
            false,
            one(404, e("not_found_error", "", "no such model".into())),
        ),
        (
            Kind::TooLong,
            false,
            one(
                400,
                e(
                    "invalid_request_error",
                    "",
                    "prompt is too long: 9 > 1".into(),
                ),
            ),
        ),
        (Kind::Overloaded, true, (502, "<html>nginx</html>".into())),
    ] {
        for wire in ALL {
            let send = |r: Req| r.send(status, &[("retry-after", "7")], &body);
            let (r, _) = ask(&f, wire, &model("m", None), &[task()], send).await;
            let t = r.map(|r| r.answer).unwrap_err();
            assert_eq!(
                (t.kind, t.passing, t.after),
                (kind, passing, Some(7)),
                "{body}"
            );
            assert!(!format!("{t:?}").contains("0123456789"), "{t:?}");
            assert!(!t.said.is_empty() && !t.said.contains('<'), "{t:?}");
        }
    }
    // Some only find out in the middle of an answer.
    let late = [
        (
            Wire::Anthropic,
            json!({ "type": "error", "error": { "type": "overloaded_error", "message": "busy" } }),
        ),
        (
            Wire::Responses,
            json!({ "type": "response.failed", "response": { "error": { "code": "server_error", "message": "busy" } } }),
        ),
        (
            Wire::Interactions,
            json!({ "event_type": "error", "error": { "code": "service_unavailable", "message": "busy" } }),
        ),
        (
            Wire::Chat,
            json!({ "error": { "code": 503, "type": "server_error", "message": "busy" } }),
        ),
    ];
    for (wire, bad) in late {
        let mut all = hello(wire);
        all.insert(3, bad);
        let (r, _) = ask(&f, wire, &model("m", None), &[task()], |r| r.stream(&all)).await;
        assert_eq!(
            r.map(|r| r.answer).unwrap_err().kind,
            Kind::Overloaded,
            "{wire:?}"
        );
    }
    // Neither the key nor the pages go where an address leads to.
    let (r, _) = ask(&f, Wire::Chat, &model("m", None), &[task()], |r| {
        let to = f.url.clone() + "/elsewhere";
        r.send(307, &[("Location", &to)], "");
    })
    .await;
    assert_eq!(r.map(|r| r.answer).unwrap_err().kind, Kind::Odd);
    assert!(!f.more().await);
}

#[tokio::test]
async fn refusals_cuts_and_broken_calls_are_recognized() {
    let f = Fake::start().await;
    let with_stop = |s: &str| {
        let mut e = fake::answer("Part", &[]);
        let n = e.len();
        e[n - 2]["delta"]["stop_reason"] = s.into();
        e
    };
    let m = model("m", None);
    for (stop, kind) in [
        ("refusal", Kind::Declined),
        ("model_context_window_exceeded", Kind::TooLong),
        ("schema_enforcement_failed", Kind::Overloaded),
    ] {
        let (r, _) = ask(&f, Wire::Anthropic, &m, &[task()], |r| {
            r.stream(&with_stop(stop))
        })
        .await;
        assert_eq!(r.map(|r| r.answer).unwrap_err().kind, kind);
    }
    let (r, _) = ask(&f, Wire::Anthropic, &m, &[task()], |r| {
        r.stream(&with_stop("max_tokens"))
    })
    .await;
    assert_eq!(r.unwrap().stop, Stop::Length);

    // The model sees what it wrote, but nothing is run.
    let (r, _) = ask(&f, Wire::Anthropic, &m, &[task()], |r| {
        r.answer("", &[("a", "act", json!("{\"x\": "))])
    })
    .await;
    let a: Answer = r.unwrap().answer;
    assert_eq!(a.calls[0].broken.as_deref(), Some("{\"x\": "));
    assert_eq!(a.raw[0]["input"], json!({ "INVALID_JSON": "{\"x\": " }));
}

#[tokio::test]
async fn servers_that_differ_a_little_are_understood() {
    let f = Fake::start().await;
    // Whole calls without an index or an id, and no count.
    let d = |d: Value| json!({ "choices": [{ "delta": d }] });
    let events = [
        d(
            json!({ "content": null, "tool_calls": [{ "function": { "name": "act", "arguments": { "x": 1 } } }] }),
        ),
        d(
            json!({ "tool_calls": [{ "id": "two", "function": { "name": "act", "arguments": "" }, "extra_content": { "s": "SEAL" } }] }),
        ),
        json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
    ];
    let (r, _) = ask(&f, Wire::Chat, &model("m", None), &[task()], |r| {
        r.stream(&events)
    })
    .await;
    let r = r.unwrap();
    assert_eq!(r.stop, Stop::Tools);
    let [one, two] = &r.answer.calls[..] else {
        panic!("{:?}", r.answer.calls)
    };
    assert_eq!((&one.input, &two.input), (&json!({ "x": 1 }), &json!({})));
    assert!(one.id.starts_with("call_") && two.id == "two");
    assert!(r.answer.raw[0].to_string().contains("SEAL"));
}

#[tokio::test]
async fn models_are_listed_with_what_is_known_of_them() {
    let f = Fake::start().await;
    let client = Client::new();
    let list = async |wire, answers: Vec<Value>| {
        let e = endpoint(&f, wire);
        let serve = async {
            for a in answers {
                let r = f.next().await;
                assert!(r.headers.contains(KEY) && r.body.is_null());
                r.json(200, &a);
            }
        };
        tokio::join!(client.models(&e), serve).0
    };
    let two = vec![
        json!({ "data": [{ "id": "a", "display_name": "A", "max_input_tokens": 9, "max_tokens": 3, "capabilities": { "image_input": { "supported": true } } }], "has_more": true, "last_id": "a" }),
        json!({ "data": [{ "id": "b" }], "has_more": false }),
    ];
    let m = list(Wire::Anthropic, two).await.unwrap();
    assert_eq!(
        (m[0].name.as_str(), m[0].window, m[0].output, m[0].sees),
        ("A", Some(9), Some(3), Some(true))
    );
    assert_eq!((m[1].name.as_str(), m[1].window), ("b", None));
    let g = json!({ "models": [
        { "name": "models/gemini-helium", "displayName": "Gemini Helium", "inputTokenLimit": 5, "supportedGenerationMethods": ["generateContent"] },
        { "name": "models/embedding-1", "supportedGenerationMethods": ["embedContent"] },
    ] });
    let m = list(Wire::Interactions, vec![g]).await.unwrap();
    assert_eq!(
        (m.len(), m[0].id.as_str(), m[0].window),
        (1, "gemini-helium", Some(5))
    );
    let m = list(
        Wire::Chat,
        vec![json!({ "data": [{ "id": "q", "context_length": 7 }] })],
    )
    .await
    .unwrap();
    assert_eq!((m[0].id.as_str(), m[0].window), ("q", Some(7)));
    // A web page answers, too.
    let e = list(Wire::Chat, vec![json!("hello")]).await.unwrap_err();
    assert_eq!(e.kind, Kind::Odd);
}
