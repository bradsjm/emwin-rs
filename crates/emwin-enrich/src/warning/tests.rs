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

#[tokio::test]
async fn two_pass_scope_and_grouping() {
    let s = server().await;
    let client = JevClient::local(&s).await;
    Mock::given(method("POST"))
        .respond_with(|req: &Request| {
            let body: Value = req.body_json().unwrap();
            let first = body["state"]["paragraphs"].is_object();
            let mut answers = json!({});
            for (topic, q) in body["questions"].as_object().unwrap() {
                let (id, score) = match (first, topic.as_str()) {
                    (true, "rescues" | "flooding" | "flooded_crossings") => ("p002", 0.91),
                    (true, "evacuation_order") => ("none", 0.899),
                    (true, _) => ("none", 0.97),
                    (false, "flooded_crossings") => ("unsupported", 0.99),
                    (false, "rescues") => ("explicitly_ended", 0.98),
                    _ => ("affirmed", 0.99),
                };
                answers[topic] = selected(q, id, score);
            }
            ResponseTemplate::new(200).set_body_json(reply(answers))
        })
        .expect(2)
        .mount(&s)
        .await;
    let mut requests = Requests::default();
    let raw=b"000\nWGUS54 KEWX 041106\nFFWEWX\nTXC265-041500-\n/O.EXT.KEWX.FF.W.0038.000000T0000Z-250704T1500Z/\n\nFlooding continues.\nAll rescues have ended.\n$$\nTXC267-041500-\n/O.NEW.KEWX.FF.W.0039.250704T1106Z-250704T1500Z/\n\nNeighbor only.\n$$";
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
    assert_eq!(requests.count, 2);
    assert_eq!(requests.usage.input_tokens, 40);
    let a: Value = reqs[1].body_json().unwrap();
    let b: Value = reqs[2].body_json().unwrap();
    assert!(!a.to_string().contains("Neighbor only"));
    assert_eq!(a["questions"].as_object().unwrap().len(), 6);
    assert_eq!(b["questions"].as_object().unwrap().len(), 3);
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
async fn controlled_warning_cases_use_only_the_hazard_topics() {
    let cases: Value =
        serde_json::from_str(include_str!("../../tests/fixtures/warnings.json")).unwrap();
    for c in cases["authored"].as_array().unwrap() {
        let profiles: &[&str] = if c["phenomena"] == "SV" {
            &["sv-w-v1", "to-w-v1"]
        } else {
            &["ff-w-v1"]
        };
        for &profile in profiles {
            let s = server().await;
            let client = JevClient::local(&s).await;
            let case = c.clone();
            Mock::given(method("POST"))
                .respond_with(move |req: &Request| {
                    let body: Value = req.body_json().unwrap();
                    let first = body["state"]["paragraphs"].is_object();
                    let mut answers = json!({});
                    for (topic, q) in body["questions"].as_object().unwrap() {
                        let id = match (
                            first,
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
                .mount(&s)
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
            if matches!(
                c["value"].as_str().unwrap(),
                "affirmed" | "explicitly_ended"
            ) {
                assert_eq!(answer["evidence"]["text"], c["text"]);
                assert_eq!(calls.count, 2);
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
                    let selected_id = if case["topic"] == *id && case["value"] == "affirmed" {
                        body["state"]["paragraphs"]
                            .as_object()
                            .map(|ps| {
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
                            })
                            .unwrap_or("affirmed")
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
