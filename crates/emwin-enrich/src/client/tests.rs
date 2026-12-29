use super::*;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

pub(crate) async fn server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .and(header("authorization", "Bearer stub"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"models":[{"name":"jev-latest"}]})),
        )
        .mount(&server)
        .await;
    server
}

pub(crate) fn reply(answers: Value) -> Value {
    json!({"model":MODEL,"answers":answers,"usage":{"input_tokens":20,"output_tokens":8}})
}

#[tokio::test]
async fn authenticate_then_verify_every_response() {
    let s = server().await;
    let client = JevClient::local(&s).await;
    let questions = BTreeMap::from([
        (
            "a".into(),
            Question::Noul {
                instructions: "Damage?".into(),
            },
        ),
        (
            "b".into(),
            Question::Choice {
                instructions: "Where?".into(),
                criteria: BTreeMap::from([
                    ("here".into(), "local".into()),
                    ("there".into(), "remote".into()),
                ]),
            },
        ),
    ]);
    let ok = reply(
        json!({"b":{"type":"choice","choice":"there","confidence":0.97,"probabilities":{"here":0.01,"there":0.99}},"a":{"type":"noul","noul":0.91}}),
    );
    for (pointer, value) in [
        ("/model", json!(MODEL)),
        ("/model", json!(null)),
        ("/model", json!("jev-latest")),
        ("/model", json!("jev-1.14.0")),
        ("/usage/input_tokens", json!(-1)),
        ("/answers/a/noul", json!(1.1)),
        ("/answers/b/choice", json!("other")),
        ("/answers/b/choice", json!("here")),
        ("/answers/a/type", json!("choice")),
        ("/answers", json!({})),
    ] {
        let mut response = ok.clone();
        *response.pointer_mut(pointer).unwrap() = value.clone();
        Mock::given(method("POST"))
            .and(path("/v1/systemone"))
            .and(header("authorization", "Bearer stub"))
            .respond_with(ResponseTemplate::new(200).set_body_json(response))
            .up_to_n_times(1)
            .expect(1)
            .mount(&s)
            .await;
        let mut requests = Requests::default();
        let result = client.classify(&json!({}), &questions, &mut requests).await;
        if value == MODEL {
            assert!(matches!(result.unwrap()["a"], Answer::Noul { noul: 0.91 }));
            let body = &s.received_requests().await.unwrap()[1].body;
            assert_eq!(
                serde_json::from_slice::<Value>(body).unwrap()["model"],
                "jev-1.16.0"
            );
            assert_eq!(
                requests.input_sha256(),
                format!("{:x}", Sha256::digest(body))
            );
        } else if pointer == "/model" {
            assert!(matches!(result, Err(EnrichmentError::ModelMismatch)));
        } else {
            assert!(matches!(result, Err(EnrichmentError::Invalid(_))));
        }
        assert_eq!(requests.count, 1);
    }
    assert_eq!(
        pack_sha256(&json!({"b":2,"a":1})).unwrap(),
        "43258cff783fe7036d8a43033f830adfc60ec037382473548ac742b888292777"
    );
}

#[tokio::test]
async fn startup_never_probes_classification() {
    for response in [
        ResponseTemplate::new(401),
        ResponseTemplate::new(200).set_body_json(json!({"models":false})),
        ResponseTemplate::new(200)
            .set_body_json(json!({"models":[]}))
            .set_delay(Duration::from_secs(5)),
    ] {
        let s = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(response)
            .mount(&s)
            .await;
        assert!(
            JevClient::start(&s.uri(), "stub", Duration::from_millis(200))
                .await
                .is_err()
        );
        assert!(
            s.received_requests()
                .await
                .unwrap()
                .iter()
                .all(|r| r.method == "GET")
        );
    }
}
