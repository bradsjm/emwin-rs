//! Protect the semantic gate from split locator scores and unsupported transitions.
//! Only these HTTP tests exercise routing and agreement on real segment boundaries.
use super::*;
use crate::client::tests::{reply, server};
use flate2::read::GzDecoder;
use wiremock::{Mock, Request, ResponseTemplate, matchers::method};

fn selected(q: &Value, id: &str, confidence: f64) -> Value {
    let scores = q["criteria"]
        .as_object()
        .unwrap()
        .keys()
        .map(|k| (k, if k == id { 1 } else { 0 }))
        .collect::<BTreeMap<_, _>>();
    json!({"type":"choice","choice":id,"confidence":confidence,"probabilities":scores})
}

// Supply the four independent FF answers only during full-segment assessment.
fn flood_reply(topic: &str, q: &Value, expected: &str, score: f64) -> Option<Value> {
    let choice = match topic {
        "flooding_actual" if expected == "affirmed" => "yes",
        "flooding_ended" if expected == "explicitly_ended" => "yes",
        "flooding_actual" | "flooding_ended" => "no",
        "flooding_possible_now" if expected == "conditional" => "yes",
        "flooding_predicted" if expected == "anticipated" => "yes",
        "flooding_possible_now" | "flooding_predicted" => "no",
        _ => return None,
    };
    Some(selected(q, choice, score))
}

#[test]
fn only_compatible_direct_evidence_establishes_observation_continuity() {
    let yes = ("yes", 0.90);
    let no = ("no", 0.96);
    for (actual, ended, expected) in [
        (yes, no, ("affirmed", 0.90)),
        (no, yes, ("explicitly_ended", 0.90)),
        (no, no, ("none", 0.96)),
        (("no", 0.90), no, ("none", 0.90)),
        (yes, yes, ("unknown", 0.90)),
        (("unclear", 0.98), no, ("unknown", 0.96)),
        (no, ("unclear", 0.92), ("unknown", 0.92)),
        (("no", 0.899), yes, ("unknown", 0.899)),
        (yes, ("no", 0.899), ("unknown", 0.899)),
        (no, ("no", 0.899), ("unknown", 0.899)),
    ] {
        assert_eq!(resolve_flood(actual, ended), expected);
    }
}

#[tokio::test]
async fn weak_locator_cannot_hide_verified_findings_or_supply_missing_evidence() {
    let s = server().await;
    let client = JevClient::local(&s).await;
    Mock::given(method("POST"))
        .respond_with(|req: &Request| {
            let body: Value = req.body_json().unwrap();
            let mut answers = json!({});
            for (topic, q) in body["questions"].as_object().unwrap() {
                if let Some(answer) = flood_reply(topic, q, "affirmed", 0.91) {
                    answers[topic] = answer;
                    continue;
                }
                let (id, score) = if q["criteria"].get("p001").is_some() {
                    ("p002", 0.53)
                } else if body["state"]["passage"].is_string() {
                    match topic.as_str() {
                        "flooded_crossings" => ("unsupported", 0.99),
                        "rescues" => ("explicitly_ended", 0.90),
                        _ => ("affirmed", 0.99),
                    }
                } else {
                    match topic.as_str() {
                        "rescues" => ("explicitly_ended", 0.98),
                        "flooded_crossings" => ("affirmed", 0.91),
                        "evacuation_order" => ("none", 0.899),
                        _ => ("none", 0.90),
                    }
                };
                answers[topic] = selected(q, id, score);
            }
            ResponseTemplate::new(200).set_body_json(reply(answers))
        })
        .expect(3)
        .mount(&s)
        .await;
    let mut requests = Requests::default();
    let raw=b"000\nWGUS54 KEWX 041106\nFFWEWX\nTXC265-041500-\n/O.EXT.KEWX.FF.W.0038.000000T0000Z-250704T1500Z/\n\nFlooding continues.\nAll rescues have ended.\n\nFlooding continues.\n$$\nTXC267-041500-\n/O.NEW.KEWX.FF.W.0039.250704T1106Z-250704T1500Z/\n\nNeighbor only.\n$$";
    let segments = emwin_parser::vtec_segment_texts_at(
        "FFWEWX.txt",
        raw,
        DateTime::from_timestamp(1751627160, 0).unwrap(),
    );
    assert_eq!(segments.len(), 2);
    let r = classify_segment(
        &client,
        "ff-w-v1",
        &json!({}),
        &segments[0].1,
        &mut requests,
    )
    .await
    .unwrap();
    assert_eq!(r["rescues"]["value"], "explicitly_ended");
    assert_eq!(r["flooding"]["score"], 0.91);
    assert_eq!(r["flooded_crossings"]["value"], "unknown");
    assert_eq!(r["evacuation_order"]["value"], "unknown");
    assert_eq!(r["camper_guidance"]["value"], "not_mentioned");
    let reqs = s.received_requests().await.unwrap();
    assert_eq!(requests.count, 3);
    assert_eq!(requests.usage.input_tokens, 60);
    assert_eq!(r["rescues"]["score"], 0.90);
    assert_eq!(r["flooding"]["value"], "affirmed");
    assert_eq!(r["flooding"]["evidence"]["selection_score"], 0.53);
    assert_eq!(r["flooding"]["evidence"]["paragraph_id"], "p002");
    let a: Value = reqs[1].body_json().unwrap();
    let locate: Value = reqs[2].body_json().unwrap();
    assert_eq!(locate["questions"].as_object().unwrap().len(), 3);
    assert_eq!(a["state"], locate["state"]);
    assert_ne!(a["state"]["rules"], RULES);
    let b: Value = reqs[3].body_json().unwrap();
    assert!(!a.to_string().contains("Neighbor only"));
    assert_eq!(a["questions"].as_object().unwrap().len(), 9);
    assert!(a["questions"].get("flooding_outlook").is_none());
    assert!(a["questions"].get("flooding").is_none());
    assert_eq!(
        r["flooding"]["assessment"]["inputs"]
            .as_object()
            .unwrap()
            .len(),
        4
    );
    assert_eq!(
        r["flooding"]["assessment"]["inputs"]["flooding_actual"]["choice"],
        "yes"
    );
    assert_eq!(
        r["flooding"]["assessment"]["inputs"]["flooding_ended"]["choice"],
        "no"
    );
    assert_eq!(r["flooding"]["assessment"]["outlook"], "none");
    for topic in ["flooding_possible_now", "flooding_predicted"] {
        assert_eq!(r["flooding"]["assessment"]["inputs"][topic]["choice"], "no");
        assert!(locate["questions"].get(topic).is_none());
        assert!(b["questions"].get(topic).is_none());
    }
    assert_eq!(b["questions"].as_object().unwrap().len(), 3);
    assert_eq!(a["state"]["rules"], b["state"]["rules"]);
    for id in ["flooding", "flooded_crossings"] {
        for request in [&locate, &b] {
            assert!(
                request["questions"][id]["instructions"]
                    .as_str()
                    .unwrap()
                    .ends_with(topics("ff-w-v1")[id])
            );
        }
    }
    assert_eq!(
        b["state"]["passage"],
        "Flooding continues.\nAll rescues have ended."
    );
    assert!(b["state"].get("paragraphs").is_none());
    for text in ["a\n\n".repeat(129), "a".repeat(16385)] {
        assert!(matches!(
            classify_segment(&client, "ff-w-v1", &json!({}), &text, &mut requests).await,
            Err(EnrichmentError::Skip(_))
        ));
    }
}

#[tokio::test]
async fn flood_tags_cannot_confirm_observations_and_forecasts_cannot_erase_them() {
    let s = server().await;
    let client = JevClient::local(&s).await;
    let mut calls = Requests::default();
    let tags = "FLASH FLOOD...OBSERVED\nFLASH FLOOD DAMAGE THREAT...CATASTROPHIC";
    assert!(matches!(
        classify_segment(&client, "ff-w-v1", &json!({}), tags, &mut calls).await,
        Err(EnrichmentError::Skip(_))
    ));
    assert_eq!(calls.count, 0);
    let text = format!(
        "{tags}\n\nWater covers Main Street.\nflash flood ...observed\n\nFLASH FLOODING IS ONGOING."
    );
    let yes = ("yes", 0.90);
    let no = ("no", 0.90);
    let weak = ("yes", 0.899);
    let unclear = ("unclear", 0.99);
    for (assessment, direct_score, now, future, expected, forecast) in [
        ("none", 0.97, weak, yes, "not_mentioned", "unknown"),
        ("none", 0.90, unclear, no, "not_mentioned", "unknown"),
        ("none", 0.97, no, yes, "not_mentioned", "anticipated"),
        ("none", 0.97, no, no, "not_mentioned", "none"),
        ("none", 0.90, yes, yes, "not_mentioned", "conditional"),
        ("none", 0.90, yes, unclear, "not_mentioned", "conditional"),
        ("none", 0.899, yes, no, "unknown", "conditional"),
        ("affirmed", 0.90, no, weak, "affirmed", "unknown"),
        ("affirmed", 0.95, no, yes, "affirmed", "anticipated"),
    ] {
        let _mock = Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                let body: Value = req.body_json().unwrap();
                let state = &body["state"];
                let mut answers = json!({});
                for (topic,q) in body["questions"].as_object().unwrap() {
                    if state["passage"].is_string() {
                        assert_eq!(state["passage"], "Water covers Main Street.");
                        assert!(q["criteria"].get("conditional").is_none());
                        answers[topic] = selected(q,"affirmed",0.98);
                    } else {
                        assert_eq!(state["paragraphs"],json!({"p002":"Water covers Main Street.","p003":"FLASH FLOODING IS ONGOING."}));
                        let options = &q["criteria"];
                        if options.get("location_list").is_some() {
                            answers[topic] = selected(q,"other",0.99);
                        } else if options.get("p002").is_some() {
                            assert!(options.get("p001").is_none());
                            answers[topic] = selected(q,"p002",0.81);
                        } else if topic == "flooding_possible_now" {
                            answers[topic] = selected(q, now.0, now.1);
                        } else if topic == "flooding_predicted" {
                            answers[topic] = selected(q, future.0, future.1);
                        } else if let Some(answer) = flood_reply(topic, q, assessment, direct_score) {
                            answers[topic] = answer;
                        } else {
                            assert!(options.get("conditional").is_none());
                            answers[topic] = selected(q,"none",0.99);
                        }
                    }
                }
                ResponseTemplate::new(200).set_body_json(reply(answers))
            })
            .expect(if expected=="affirmed" {3} else {1} + u64::from(forecast=="unknown"))
            .mount_as_scoped(&s).await;
        let result = classify_segment(&client, "ff-w-v1", &json!({}), &text, &mut calls)
            .await
            .unwrap();
        let finding = &result["flooding"];
        assert_eq!(finding["value"], expected);
        assert_eq!(finding["score"], direct_score);
        let resolved = if expected == "affirmed" {
            &finding["assessment"]
        } else {
            &finding["answer"]
        };
        assert_eq!(resolved["outlook"], forecast);
        for (id, (choice, confidence)) in [
            ("flooding_possible_now", now),
            ("flooding_predicted", future),
        ] {
            assert_eq!(resolved["inputs"][id]["choice"], choice);
            assert_eq!(resolved["inputs"][id]["confidence"], confidence);
        }
        if expected == "affirmed" {
            assert_eq!(
                result["flooding"]["evidence"]["text"],
                "Water covers Main Street."
            );
        } else {
            assert!(result["flooding"].get("evidence").is_none());
            assert_eq!(
                result["flooding"]["answer"]["confidence"],
                result["flooding"]["score"]
            );
            if expected == "not_mentioned" {
                assert_eq!(resolved["choice"], "none");
            }
        }
    }
}

// A geographic list may clarify an uncertain forecast, never replace a site-specific report.
#[tokio::test]
async fn only_trusted_pure_lists_prompt_a_separate_forecast_check() {
    let s = server().await;
    let client = JevClient::local(&s).await;
    let text = "FLASH FLOOD...OBSERVED\n\nLocations that will experience flooding include Hillside.\n\nWater covers Main Street. Further flooding is expected by noon.";
    let yes = ("yes", 0.90);
    let no = ("no", 0.94);
    let weak = ("yes", 0.899);
    for (role, initial, retry, forecast, extra_calls) in [
        (
            ("location_list", 0.90),
            (no, weak),
            (no, yes),
            "anticipated",
            2,
        ),
        (("location_list", 0.97), (no, weak), (no, no), "none", 2),
        (
            ("location_list", 0.97),
            (weak, no),
            (yes, weak),
            "conditional",
            2,
        ),
        (("location_list", 0.97), (no, weak), (yes, no), "unknown", 2),
        (("location_list", 0.97), (weak, yes), (no, no), "unknown", 2),
        (
            ("location_list", 0.97),
            (no, weak),
            (no, weak),
            "unknown",
            2,
        ),
        (("location_list", 0.899), (no, weak), (no, no), "unknown", 1),
        (("mixed", 0.99), (no, weak), (no, no), "unknown", 1),
        (
            ("location_list", 0.99),
            (no, yes),
            (no, no),
            "anticipated",
            0,
        ),
    ] {
        let _mock = Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                let body: Value = req.body_json().unwrap();
                let mut answers = json!({});
                let follow_up = body["questions"].get("flooding_possible_now").is_some()
                    && body["questions"].as_object().unwrap().len() == 2;
                let pair = if follow_up { retry } else { initial };
                for (id, q) in body["questions"].as_object().unwrap() {
                    let (choice, score) = match id.as_str() {
                        "p002" => role,
                        "p003" => ("mixed", 0.99),
                        "flooding_possible_now" => pair.0,
                        "flooding_predicted" => pair.1,
                        "flooding_actual" => yes,
                        "flooding_ended" => no,
                        "flooding" if q["criteria"].get("p003").is_some() => ("p003", 0.52),
                        "flooding" => ("affirmed", 0.99),
                        _ => ("none", 0.95),
                    };
                    answers[id] = selected(q, choice, score);
                }
                ResponseTemplate::new(200).set_body_json(reply(answers))
            })
            .expect(3 + extra_calls)
            .mount_as_scoped(&s)
            .await;
        let mut calls = Requests::default();
        let result = classify_segment(&client, "ff-w-v1", &json!({}), text, &mut calls)
            .await
            .unwrap();
        let flood = &result["flooding"];
        assert_eq!(flood["value"], "affirmed");
        assert_eq!(flood["score"], 0.90);
        assert_eq!(flood["evidence"]["paragraph_id"], "p003");
        let a = &flood["assessment"];
        assert_eq!(a["outlook"], forecast);
        assert_eq!(a["inputs"]["flooding_predicted"]["confidence"], initial.1.1);
        assert_eq!(u64::from(calls.count), 3 + extra_calls);
        let reqs = s.received_requests().await.unwrap();
        let sent: Vec<Value> = reqs
            .iter()
            .rev()
            .take(calls.count as usize)
            .rev()
            .map(|r| r.body_json().unwrap())
            .collect();
        assert_eq!(sent[0]["state"], sent[sent.len() - 2]["state"]);
        assert_eq!(
            sent.last().unwrap()["state"]["passage"],
            sent[0]["state"]["paragraphs"]["p003"]
        );
        if extra_calls >= 1 {
            assert_eq!(sent[1]["questions"].as_object().unwrap().len(), 2);
            assert_eq!(a["paragraph_roles"]["p002"]["choice"], role.0);
            assert_eq!(a["paragraph_roles"]["p003"]["choice"], "mixed");
        }
        if extra_calls == 2 {
            assert_eq!(sent[2]["questions"].as_object().unwrap().len(), 2);
            let mut filtered = sent[0]["state"].clone();
            filtered["paragraphs"]
                .as_object_mut()
                .unwrap()
                .remove("p002");
            assert_eq!(sent[2]["state"], filtered);
            assert_eq!(
                a["forecast_review"]["flooding_possible_now"]["choice"],
                retry.0.0
            );
            assert_eq!(
                a["forecast_review"]["flooding_predicted"]["choice"],
                retry.1.0
            );
        }
    }
}

#[tokio::test]
async fn a_location_list_alone_cannot_establish_a_negative_forecast() {
    let s = server().await;
    let client = JevClient::local(&s).await;
    Mock::given(method("POST"))
        .respond_with(|req: &Request| {
            let body: Value = req.body_json().unwrap();
            let mut answers = json!({});
            for (id, q) in body["questions"].as_object().unwrap() {
                let answer = match id.as_str() {
                    "p001" => "location_list",
                    "flooding_predicted" => "unclear",
                    "flooding_possible_now" | "flooding_actual" | "flooding_ended" => "no",
                    _ => "none",
                };
                answers[id] = selected(q, answer, 0.98);
            }
            ResponseTemplate::new(200).set_body_json(reply(answers))
        })
        .expect(2)
        .mount(&s)
        .await;
    let mut calls = Requests::default();
    let result = classify_segment(
        &client,
        "ff-w-v1",
        &json!({}),
        "Locations include Hillside.",
        &mut calls,
    )
    .await
    .unwrap();
    let assessment = &result["flooding"]["answer"];
    assert_eq!(calls.count, 2);
    assert_eq!(assessment["outlook"], "unknown");
    assert_eq!(
        assessment["paragraph_roles"]["p001"]["choice"],
        "location_list"
    );
    assert!(assessment.get("forecast_review").is_none());
}

#[tokio::test]
async fn disputed_polarity_or_missing_citation_never_becomes_a_change() {
    let s = server().await;
    let client = JevClient::local(&s).await;
    Mock::given(method("POST"))
        .respond_with(|req: &Request| {
            let body: Value = req.body_json().unwrap();
            let mut answers = json!({});
            for (id, q) in body["questions"].as_object().unwrap() {
                if let Some(answer) = flood_reply(id, q, "explicitly_ended", 0.99) {
                    answers[id] = answer;
                    continue;
                }
                let (choice, confidence) = if q["criteria"].get("p001").is_some() {
                    match id.as_str() {
                        "higher_ground" => ("none", 0.99),
                        "camper_guidance" => {
                            panic!("Low-confidence assessment triggered attribution")
                        }
                        _ => ("p001", 0.99),
                    }
                } else if body["state"]["passage"].is_string() {
                    match id.as_str() {
                        "rescues" => ("explicitly_ended", 0.99),
                        "flooded_crossings" => ("affirmed", 0.899),
                        "higher_ground" => panic!("Missing citation triggered verification"),
                        _ => ("affirmed", 0.99),
                    }
                } else {
                    match id.as_str() {
                        "camper_guidance" => ("affirmed", 0.899),
                        "evacuation_order" => ("unclear", 0.98),
                        _ => ("affirmed", 0.99),
                    }
                };
                answers[id] = selected(q, choice, confidence);
            }
            ResponseTemplate::new(200).set_body_json(reply(answers))
        })
        .expect(3)
        .mount(&s)
        .await;
    let result = classify_segment(
        &client,
        "ff-w-v1",
        &json!({}),
        "Flooding continues. All rescues ended.",
        &mut Requests::default(),
    )
    .await
    .unwrap();
    assert_eq!(result.as_object().unwrap().len(), 6);
    for (id, answer) in result.as_object().unwrap() {
        assert_eq!(answer["value"], "unknown", "{id}");
    }
    assert!(result["higher_ground"].get("evidence").is_none());
    assert!(result["camper_guidance"].get("selection").is_none());
}

#[tokio::test]
async fn controlled_warning_cases_use_only_the_hazard_topics() {
    let cases: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/warnings.json")).unwrap();
    let s = server().await;
    let client = JevClient::local(&s).await;
    for c in cases["authored"].as_array().unwrap() {
        let profiles: &[&str] = if c["phenomena"] == "SV" {
            &["sv-w-v1", "to-w-v1"]
        } else {
            &["ff-w-v1"]
        };
        for &profile in profiles {
            let case = c.clone();
            let _case_response = Mock::given(method("POST"))
                .respond_with(move |req: &Request| {
                    let body: Value = req.body_json().unwrap();
                    if profile != "ff-w-v1" {
                        assert_eq!(body["state"]["rules"], RULES);
                    }
                    let mut answers = json!({});
                    for (topic, q) in body["questions"].as_object().unwrap() {
                        let flood = if case["topic"] == "flooding" {
                            if matches!(
                                topic.as_str(),
                                "flooding_possible_now" | "flooding_predicted"
                            ) {
                                case["outlook"].as_str().unwrap_or("none")
                            } else {
                                case["value"].as_str().unwrap()
                            }
                        } else {
                            "none"
                        };
                        if let Some(answer) = flood_reply(topic, q, flood, 0.97) {
                            answers[topic] = answer;
                            continue;
                        }
                        let id = match (
                            q["criteria"].get("p001").is_some(),
                            topic == &case["topic"],
                            case["value"].as_str().unwrap(),
                        ) {
                            (_, false, _) | (_, _, "not_mentioned") => "none",
                            (_, _, "unknown") => "unclear",
                            (true, _, _) => "p001",
                            (false, _, verdict) => verdict,
                        };
                        answers[topic] = selected(q, id, 0.97);
                    }
                    ResponseTemplate::new(200).set_body_json(reply(answers))
                })
                .mount_as_scoped(&s)
                .await;
            let mut calls = Requests::default();
            let result = classify_segment(
                &client,
                profile,
                &json!({}),
                c["text"].as_str().unwrap(),
                &mut calls,
            )
            .await
            .unwrap();
            let expected: &[&str] = if profile == "ff-w-v1" {
                &[
                    "camper_guidance",
                    "evacuation_order",
                    "flooded_crossings",
                    "flooding",
                    "higher_ground",
                    "rescues",
                ]
            } else {
                &["reported_damage", "rescues", "shelter_now"]
            };
            assert_eq!(
                result
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                expected
            );
            let answer = &result[c["topic"].as_str().unwrap()];
            assert_eq!(answer["value"], c["value"]);
            if let Some(outlook) = c.get("outlook") {
                let resolution = answer.get("assessment").unwrap_or(&answer["answer"]);
                assert_eq!(&resolution["outlook"], outlook);
            }
            if matches!(
                c["value"].as_str().unwrap(),
                "affirmed" | "explicitly_ended"
            ) {
                assert_eq!(answer["evidence"]["text"], c["text"]);
                assert_eq!(calls.count, 3);
            } else {
                assert_eq!(calls.count, 1);
            }
        }
    }
}

#[tokio::test]
async fn kerr_evidence_replay_with_controlled_answers() {
    let sources: Value = serde_json::from_reader(GzDecoder::new(
        &include_bytes!("../../../../web/audit/sources.json.gz")[..],
    ))
    .unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/warnings.json")).unwrap();
    for c in cases["history"].as_array().unwrap() {
        let key = c["key"].as_str().unwrap();
        let record = &sources[key];
        let text = record["text"].as_str().unwrap();
        let time = record["time"]
            .as_str()
            .unwrap()
            .parse::<DateTime<chrono::Utc>>()
            .unwrap();
        assert_eq!(time.format("%Y%m%d%H%M").to_string(), key[..12]);
        assert_eq!(
            format!("{:x}", Sha256::digest(text.as_bytes())),
            record["sha256"]
        );
        let segments =
            emwin_parser::vtec_segment_texts_at(&format!("{key}.txt"), text.as_bytes(), time);
        let segment = &segments[c["source_index"].as_u64().unwrap() as usize].1;
        let quote = c["text"].as_str().unwrap();
        assert!(
            segment
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains(quote),
            "{key} missing {quote}"
        );
        let s = server().await;
        let client = JevClient::local(&s).await;
        let case = c.clone();
        Mock::given(method("POST"))
            .respond_with(move |req: &Request| {
                let body: Value = req.body_json().unwrap();
                let mut answers = json!({});
                for (id, q) in body["questions"].as_object().unwrap() {
                    let flood = if case["topic"] == "flooding" {
                        case["value"].as_str().unwrap()
                    } else {
                        "none"
                    };
                    if let Some(answer) = flood_reply(id, q, flood, 0.99) {
                        answers[id] = answer;
                        continue;
                    }
                    let selected_id = if case["topic"] == *id && case["value"] == "affirmed" {
                        if q["criteria"].get("p001").is_some() {
                            let ps = body["state"]["paragraphs"].as_object().unwrap();
                            ps.iter()
                                .find(|(_, p)| {
                                    p.as_str()
                                        .unwrap()
                                        .split_whitespace()
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                        .contains(case["text"].as_str().unwrap())
                                })
                                .unwrap()
                                .0
                                .as_str()
                        } else {
                            "affirmed"
                        }
                    } else {
                        "none"
                    };
                    answers[id] = selected(q, selected_id, 0.99);
                }
                ResponseTemplate::new(200).set_body_json(reply(answers))
            })
            .mount(&s)
            .await;
        let r = classify_segment(
            &client,
            "ff-w-v1",
            &json!({}),
            segment,
            &mut Requests::default(),
        )
        .await
        .unwrap();
        assert_eq!(r[c["topic"].as_str().unwrap()]["value"], c["value"]);
        for id in c["exclude"].as_array().into_iter().flatten() {
            assert_ne!(r[id.as_str().unwrap()]["value"], "affirmed");
        }
    }
}
