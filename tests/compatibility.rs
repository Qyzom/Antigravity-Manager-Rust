//! Offline protocol contracts. All events are synthetic; no credentials or upstream calls.
use amr::proxy::{antigravity as ag, server::responses_handler as responses, stream};
use bytes::Bytes;
use futures_util::{stream::iter, Stream, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;

#[tokio::test]
async fn first_data_is_delivered_before_completion_or_eof() {
    let first = frame(json!({"candidates":[{"content":{"parts":[{"text":"early"}]}}]}));
    let source =
        || Box::pin(iter([Ok(Bytes::from(first.clone()))]).chain(futures_util::stream::pending()));
    let openai =
        stream::process_antigravity_to_openai_stream(source(), "chat".into(), "test".into(), None);
    let claude =
        stream::process_antigravity_to_claude_stream(source(), "msg".into(), "test".into(), None);
    for mut output in [openai.boxed(), claude.boxed()] {
        tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(item) = output.next().await {
                if std::str::from_utf8(&item.unwrap())
                    .unwrap()
                    .contains("early")
                {
                    return;
                }
            }
            panic!("ended without the first delta");
        })
        .await
        .expect("adapter buffered the entire stream");
    }
}

#[tokio::test]
async fn cancellation_releases_only_the_affected_account_slot() {
    use amr::proxy::balancer::LoadBalancer;
    let balancer = LoadBalancer::new();
    let slot = balancer.acquire_account_slot("a", 1, 0).await;
    let stream = stream::attach_slot_guard(futures_util::stream::pending(), slot);
    let mut queued = Box::pin(balancer.acquire_account_slot("a", 1, 0));
    assert!(futures_util::poll!(&mut queued).is_pending());
    let _other = tokio::time::timeout(
        Duration::from_secs(1),
        balancer.acquire_account_slot("b", 1, 0),
    )
    .await
    .unwrap();
    drop(stream);
    let _acquired = tokio::time::timeout(Duration::from_secs(1), queued)
        .await
        .unwrap();
}

#[test]
fn quota_reset_is_scoped_to_account_and_model() {
    use amr::proxy::balancer::LoadBalancer;
    let balancer = LoadBalancer::new();
    let model = Some("gemini-helium-high");
    balancer.record_quota_exhausted("a", model, 600, None);
    balancer.record_quota_exhausted("a", model, 30, None);
    balancer.record_quota_exhausted("b", model, 300, None);
    assert!(
        balancer
            .get_quota_lockout_remaining_secs("a", model)
            .unwrap()
            > 590
    );
    assert_eq!(
        balancer.get_quota_lockout_remaining_secs("a", Some("gemini-3-flash")),
        None
    );
    balancer.clear_quota_lockouts_for_account("a");
    assert_eq!(balancer.get_quota_lockout_remaining_secs("a", model), None);
    assert!(balancer
        .get_quota_lockout_remaining_secs("b", model)
        .is_some());
}

#[tokio::test]
async fn explicit_done_allows_content_without_a_finish_reason() {
    let wire = frame(json!({"candidates":[{"content":{"parts":[{"text":"hello"}]}}]}))
        + "data: [DONE]\n\ndata: bad\n\n";
    let (o, c) = both(&wire, 1).await;
    assert_eq!(joined(&o, "/choices/0/finish_reason"), "stop");
    assert_eq!(joined(&c, "/delta/stop_reason"), "end_turn");
    assert_eq!(o.iter().filter(|e| e["usage"].is_object()).count(), 1);
}

#[tokio::test]
async fn thinking_signatures_do_not_leak_into_the_next_block() {
    let full = candidate(
        json!([{"thought":true,"text":"first","thoughtSignature":"fixture"},{"text":"middle"},{"thought":true,"text":"second"},{"text":"end"}]),
        "STOP",
    );
    let (_, events) = both(&frame(full.clone()), 4).await;
    assert_eq!(joined(&events, "/delta/signature"), "fixture");
    let signature = events
        .iter()
        .find(|e| e["delta"]["type"] == "signature_delta")
        .unwrap();
    assert_eq!(signature["index"], 0);
    let buffered = ag::convert_antigravity_response_to_claude(&full, "test");
    assert_eq!(buffered["content"][0]["signature"], "fixture");
    assert!(buffered["content"][2].get("signature").is_none());
}

fn frame(value: Value) -> String {
    format!("data: {}\r\n\r\n", json!({"response":value}))
}

fn candidate(parts: Value, finish: &str) -> Value {
    json!({"candidates":[{"content":{"role":"model","parts":parts},"finishReason":finish}]})
}

async fn collect(stream: impl Stream<Item = Result<Bytes, std::io::Error>>) -> Vec<Value> {
    let mut stream = Box::pin(stream);
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(chunk) = stream.next().await {
            raw.extend_from_slice(&chunk.unwrap());
        }
    })
    .await
    .expect("stream stalled");
    String::from_utf8(raw)
        .unwrap()
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .map(|s| {
            if s == "[DONE]" {
                json!(s)
            } else {
                serde_json::from_str(s).unwrap()
            }
        })
        .collect()
}

async fn both(wire: &str, width: usize) -> (Vec<Value>, Vec<Value>) {
    let bytes = Bytes::copy_from_slice(wire.as_bytes());
    let input = || {
        let chunks: Vec<_> = bytes
            .chunks(width)
            .map(|chunk| Ok(Bytes::copy_from_slice(chunk)))
            .collect();
        Box::pin(iter(chunks))
    };
    let openai =
        stream::process_antigravity_to_openai_stream(input(), "chat".into(), "test".into(), None);
    let claude =
        stream::process_antigravity_to_claude_stream(input(), "msg".into(), "test".into(), None);
    (collect(openai).await, collect(claude).await)
}

fn joined(events: &[Value], pointer: &str) -> String {
    events
        .iter()
        .filter_map(|e| e.pointer(pointer)?.as_str())
        .collect()
}

#[tokio::test]
async fn streaming_matches_buffered_text_reasoning_images_and_whitespace() {
    let parts = json!([{"thought":true,"text":"plan"},{"text":"  Привет 🚀\n```rs\n"},{"text":"  fn main() {}\n```\n"},{"inlineData":{"mimeType":"image/png","data":"YQ=="}}]);
    let full = candidate(parts, "STOP");
    let buffered = ag::convert_antigravity_response_to_openai(&full, "test");
    let expected = buffered.choices[0].message.content.as_str().unwrap();
    assert!(expected.contains("1 bytes"));
    let wire = format!(": ping\r\n\r\n{}data: [DONE]\n\n", frame(full));
    for width in [1, 2, 7, 31, 4096] {
        let (o, c) = both(&wire, width).await;
        assert_eq!(joined(&o, "/choices/0/delta/content"), expected);
        assert_eq!(joined(&c, "/delta/text"), expected);
        assert_eq!(joined(&o, "/choices/0/delta/reasoning_content"), "plan");
        assert_eq!(joined(&c, "/delta/thinking"), "plan");
        assert_eq!(o.iter().filter(|v| **v == "[DONE]").count(), 1);
        assert_eq!(c.iter().filter(|v| v["type"] == "message_stop").count(), 1);
    }
}

#[tokio::test]
async fn late_usage_after_finish_is_emitted_once() {
    let wire = frame(candidate(json!([{"text":"hello"}]), "STOP"))
        + &frame(json!({"usageMetadata":{
            "promptTokenCount":23,"candidatesTokenCount":11,"thoughtsTokenCount":7,"cachedContentTokenCount":4
        }}))
        + "data: [DONE]\n\n";
    let (o, c) = both(&wire, 3).await;
    let usages: Vec<_> = o
        .iter()
        .filter_map(|e| e.get("usage").filter(|u| u.is_object()))
        .collect();
    assert_eq!(usages.len(), 1);
    assert_eq!(usages[0]["prompt_tokens"], 23);
    assert_eq!(usages[0]["completion_tokens"], 11);
    assert_eq!(usages[0]["prompt_tokens_details"]["cached_tokens"], 4);
    assert_eq!(
        usages[0]["completion_tokens_details"]["reasoning_tokens"],
        7
    );
    let last = c.iter().find(|e| e["type"] == "message_delta").unwrap();
    assert_eq!(last["usage"]["output_tokens"], 11);
    assert_eq!(last["usage"]["input_tokens"], 23);
    assert_eq!(last["usage"]["cache_read_input_tokens"], 4);
}

#[tokio::test]
async fn malformed_empty_and_interrupted_streams_never_report_success() {
    let partial = frame(json!({"candidates":[{"content":{"parts":[{"text":"partial"}]}}]}));
    for wire in [
        "",
        ": ping\n\n",
        "data: [DONE]\n\n",
        "data: {",
        "data: {\"error\":{\"message\":\"private detail\"}}\n\n",
        &partial,
        &format!("{partial}data: {{"),
    ] {
        let (o, c) = both(wire, 1).await;
        assert!(o.iter().any(|e| e["error"].is_object()), "{wire:?}");
        assert!(c.iter().any(|e| e["type"] == "error"));
        assert!(!c.iter().any(|e| e["type"] == "message_stop"));
        assert!(joined(&o, "/choices/0/finish_reason").is_empty());
        assert!(!format!("{o:?}{c:?}").contains("private detail"));
    }
}

#[tokio::test]
async fn stop_reasons_agree_across_adapters() {
    for (input, openai, claude) in [
        ("STOP", "stop", "end_turn"),
        ("MAX_TOKENS", "length", "max_tokens"),
        ("SAFETY", "content_filter", "refusal"),
        ("SPII", "content_filter", "refusal"),
        ("BLOCKLIST", "content_filter", "refusal"),
        ("RECITATION", "content_filter", "refusal"),
        ("PROHIBITED_CONTENT", "content_filter", "refusal"),
        ("prompt", "content_filter", "refusal"),
    ] {
        let full = if input == "prompt" {
            json!({"promptFeedback":{"blockReason":"SAFETY"}})
        } else {
            candidate(json!([{"text":"part"}]), input)
        };
        assert_eq!(
            ag::convert_antigravity_response_to_openai(&full, "test").choices[0]
                .finish_reason
                .as_deref(),
            Some(openai)
        );
        assert_eq!(
            ag::convert_antigravity_response_to_claude(&full, "test")["stop_reason"],
            claude
        );
        let (o, c) = both(frame(full).trim_end(), 5).await;
        assert_eq!(joined(&o, "/choices/0/finish_reason"), openai, "{input}");
        assert_eq!(joined(&c, "/delta/stop_reason"), claude, "{input}");
    }
}

#[tokio::test]
async fn alternating_reasoning_text_and_parallel_tools_keep_blocks_and_ids() {
    let full = candidate(
        json!([{"thought":true,"text":"first"},{"text":"check"},{"thought":true,"text":"second"},
        {"functionCall":{"id":"a","name":"lookup","args":{"q":"東京"}}},
        {"functionCall":{"id":"b","name":"sum","args":{"x":2}}}]),
        "STOP",
    );
    let (o, c) = both(&frame(full.clone()), 2).await;
    let calls: Vec<_> = o
        .iter()
        .filter_map(|e| e.pointer("/choices/0/delta/tool_calls/0"))
        .collect();
    assert_eq!(calls.len(), 2);
    for (i, id) in ["a", "b"].iter().enumerate() {
        assert_eq!(calls[i]["id"], *id);
        assert_eq!(calls[i]["index"], i);
        let args: Value =
            serde_json::from_str(calls[i]["function"]["arguments"].as_str().unwrap()).unwrap();
        assert_eq!(
            args,
            full["candidates"][0]["content"]["parts"][3 + i]["functionCall"]["args"]
        );
    }
    let mut active = None;
    let mut index = 0;
    for e in &c {
        match e["type"].as_str().unwrap() {
            "content_block_start" => {
                assert!(active.is_none());
                assert_eq!(e["index"], index);
                active = Some(index);
            }
            "content_block_delta" => assert_eq!(e["index"], active.unwrap()),
            "content_block_stop" => {
                assert_eq!(e["index"], active.take().unwrap());
                index += 1;
            }
            _ => {}
        }
    }
    assert_eq!(index, 5);
    assert!(active.is_none());
    assert_eq!(joined(&o, "/choices/0/finish_reason"), "tool_calls");
    assert_eq!(joined(&c, "/delta/stop_reason"), "tool_use");
    let buffered = ag::convert_antigravity_response_to_claude(&full, "test");
    let types: Vec<_> = buffered["content"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        ["thinking", "text", "thinking", "tool_use", "tool_use"]
    );
}

#[test]
fn responses_marks_filtered_and_truncated_generations_incomplete() {
    for (finish, reason) in [
        ("length", "max_output_tokens"),
        ("content_filter", "content_filter"),
    ] {
        let input = json!({"choices":[{"message":{"content":"partial"},"finish_reason":finish}]});
        let out = responses::convert_chat_json_to_responses(&input, "test");
        assert_eq!(out["status"], "incomplete");
        assert_eq!(out["incomplete_details"]["reason"], reason);
        assert_eq!(out["output"][0]["status"], "incomplete");
    }
}

#[test]
fn responses_parallel_tool_results_match_their_calls_even_in_reverse_order() {
    let isolated = tempfile::tempdir().unwrap();
    amr::config::AppConfig::set_custom_config_path(isolated.path().join("config.json"));
    let input = json!({"model":"gemini-3-flash","input":[{"role":"user","content":"test"},
        {"type":"function_call","call_id":"a","name":"alpha","arguments":"{}"},
        {"type":"function_call","call_id":"b","name":"beta","arguments":"{}"},
        {"type":"function_call_output","call_id":"b","output":"second"},
        {"type":"function_call_output","call_id":"a","output":"first"}]});
    let chat = responses::convert_responses_request_to_chat(&input);
    let unsigned = ag::build_antigravity_payload(&chat, "gemini-3-flash", None, None);
    let turns = unsigned["request"]["contents"].as_array().unwrap();
    assert_eq!(
        turns[2]["parts"][0]["text"],
        "[Tool result for beta: second]"
    );
    assert_eq!(
        turns[3]["parts"][0]["text"],
        "[Tool result for alpha: first]"
    );
    ag::record_thought_signature("a", "alpha", "fixture-a");
    ag::record_thought_signature("b", "beta", "fixture-b");
    let payload = ag::build_antigravity_payload(&chat, "gemini-3-flash", None, None);
    let turns = payload["request"]["contents"].as_array().unwrap();
    let results: Vec<_> = turns
        .iter()
        .flat_map(|m| m["parts"].as_array().unwrap())
        .filter_map(|p| p.get("functionResponse"))
        .collect();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["name"], "beta");
    assert_eq!(results[1]["name"], "alpha");
}

#[tokio::test]
async fn claude_to_openai_stream_handles_error_event_and_early_message_stop() {
    let err_wire = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5}}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"message\":\"overloaded\"}}\n\n"
    );
    let err_stream = stream::process_claude_to_openai_stream(
        Box::pin(iter([Ok(Bytes::from_static(err_wire.as_bytes()))])),
        "chat".into(),
        "claude-sonnet-4-6".into(),
        None,
    );
    let err_events = collect(err_stream).await;
    assert!(err_events
        .iter()
        .any(|e| e.pointer("/error/message") == Some(&json!("overloaded"))));
    assert!(joined(&err_events, "/choices/0/finish_reason").is_empty());

    let stop_wire = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":7}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
    );
    let stop_stream = stream::process_claude_to_openai_stream(
        Box::pin(iter([Ok(Bytes::from_static(stop_wire.as_bytes()))])),
        "chat".into(),
        "claude-sonnet-4-6".into(),
        None,
    );
    let stop_events = collect(stop_stream).await;
    assert_eq!(joined(&stop_events, "/choices/0/delta/content"), "hi");
    assert_eq!(joined(&stop_events, "/choices/0/finish_reason"), "stop");
    assert!(stop_events.iter().any(|e| e["usage"].is_object()));
    assert_eq!(stop_events.last().unwrap(), &json!("[DONE]"));
}

#[test]
fn balancer_reconcile_clears_429_health_and_blocks_client_suffix_bypass() {
    use amr::config::{AccountModelStatus, AppConfig, UpstreamAccount};
    use amr::proxy::balancer::{HealthStage, LoadBalancer};

    let mut cfg = AppConfig::default();
    cfg.accounts.push(UpstreamAccount {
        id: "acc-1".into(),
        name: "one".into(),
        api_key: "tok".into(),
        is_active: true,
        claude_percent: 100,
        claude_weekly_percent: 100,
        gemini_percent: 100,
        gemini_weekly_percent: 100,
        available_models: vec![
            AccountModelStatus {
                id: "gemini-3-flash".into(),
                provider: "gemini".into(),
                remaining_fraction: 1.0,
                modality: "chat".into(),
                ..Default::default()
            },
            AccountModelStatus {
                id: "claude-sonnet-4-6".into(),
                provider: "claude".into(),
                remaining_fraction: 1.0,
                modality: "chat".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    });

    let lb = LoadBalancer::new();
    // Model-level lockout must block client-suffixed requests too, without poisoning other models.
    lb.record_quota_exhausted("acc-1", Some("gemini-3-flash"), 600, None);
    assert!(lb.select_account_excluding(&cfg, "gemini-3-flash [high]", None, &[]).is_err());
    assert!(lb.select_account_excluding(&cfg, "claude-sonnet-4-6", None, &[]).is_ok());

    // Account-wide lockout + recovery sync must clear both cooldown and 429 health stage.
    lb.record_quota_exhausted("acc-1", None, 600, None);
    assert!(lb.select_account_excluding(&cfg, "claude-sonnet-4-6", None, &[]).is_err());
    lb.reconcile_synced_account_models("acc-1", &cfg.accounts[0].available_models);
    assert_eq!(lb.get_health_status("acc-1").0, HealthStage::Healthy);
    assert!(lb.select_account_excluding(&cfg, "claude-sonnet-4-6", None, &[]).is_ok());
    assert!(lb.select_account_excluding(&cfg, "gemini-3-flash [high]", None, &[]).is_ok());
}
