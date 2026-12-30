//! Resolve uncertain flash flood forecasts without changing the observation or its citations.

use super::{ACCEPT, decision};
use crate::{
    EnrichmentError, JevClient,
    client::{Answer, Question, Requests, pack_sha256},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Treat the quoted paragraph as the sole evidence, even when the state contains adjacent predictions.
const CONTEXT: &str = "Read each quoted paragraph independently. The full warning supplies context only. Never borrow evidence from another paragraph. A statement must concern flooding in this event. Headers, coordinates, VTEC, hazard and impact templates, safety advice and forecasts of rain alone are not flood predictions. Routine lists like 'locations that will experience flooding include...' describe geography, not a prediction. Count a separate prediction for a specific site, even alongside a list. Distinguish 'expected to be occurring' (possible now) from 'expected to begin shortly' (future only).";
/// Each decision can coexist with others except for a claim of geography alone.
const FACTS: [(&str, &str); 5] = [
    (
        "onset",
        "Does it expressly suggest flooding may ALREADY be happening without confirming it? Include 'ongoing or expected to begin'. Exclude definite observations and future-only possibilities.",
    ),
    (
        "future",
        "Does it predict future flooding, including possible onset, additional flooding, persistence or worsening? Exclude location lists, observations alone and 'no longer expected'.",
    ),
    (
        "observed",
        "Does it directly report current flooding or water covering roads? Exclude uncertain onset, high rainfall and predicted impacts.",
    ),
    (
        "geography",
        "Does it list places for geographic coverage only, with no independent observation, prediction or withdrawal?",
    ),
    (
        "withdrawn",
        "Does it expressly withdraw a flood forecast, such as 'flooding is no longer expected'? Exclude cancellation, expiration or receding water alone.",
    ),
];
/// Leave framing space within the 64k aggregate and 32k single-question token limits.
const BATCH_BYTES: usize = 60_000;
/// Bound escaped UTF-8 bytes rather than estimating tokens from character counts.
const QUESTION_BYTES: usize = 30_000;

/// Repeat the target passage in each question so its ID is not the only attribution cue.
fn questions(id: &str, text: &str) -> impl Iterator<Item = (String, Question)> {
    FACTS.into_iter().map(move |(fact, prompt)| {
        (
            format!("{id}_{fact}"),
            Question::Choice {
                instructions: format!("Only paragraph {id}: {prompt}\n\n{text}"),
                criteria: [
                    ("yes", "Direct evidence in this paragraph."),
                    ("no", "Absent or excluded in this paragraph."),
                    ("unclear", "Conflicting or unintelligible wording here."),
                ]
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .into(),
            },
        )
    })
}

/// Include the exact prompts and policy in the flash flood revision, not in unrelated hazard hashes.
pub(super) fn revision() -> Result<String, EnrichmentError> {
    pack_sha256(&(
        CONTEXT,
        questions("p001", "").collect::<BTreeMap<_, _>>(),
        BATCH_BYTES,
        QUESTION_BYTES,
        "v9: only unknown; onset before future; require complete negatives; reject contrary initial facts, geography conflicts and competing withdrawals",
    ))
}

/// Retain all direct witnesses in source order. Never infer absence from a missing or weak negative.
fn resolve<'a>(
    ids: impl Iterator<Item = &'a String>,
    answers: &BTreeMap<String, Answer>,
    initial_now: (&str, f64),
    initial_future: (&str, f64),
) -> Result<(&'static str, Vec<&'a str>), EnrichmentError> {
    // Count only facts clearing the original unrounded semantic threshold.
    let confident = |(choice, score): (&str, f64)| {
        if score >= ACCEPT {
            match choice {
                "yes" => Some(true),
                "no" => Some(false),
                _ => None,
            }
        } else {
            None
        }
    };
    // Preserve both kinds of positive evidence until precedence is known.
    let mut onset = Vec::new();
    // A future forecast cannot resolve an uncertain onset classification.
    let mut future = Vec::new();
    // A negative for the segment requires a reliable negative in every paragraph.
    let mut no_onset = true;
    // Absence of a positive witness alone is insufficient for a negative.
    let mut no_future = true;
    // A forecast withdrawal might refer to a different place than a prediction.
    let mut no_withdrawal = true;
    for id in ids {
        // The client already validated the complete set of answer keys.
        let fact = |name: &str| decision(&answers[&format!("{id}_{name}")]).map(confident);
        // Each forecast interpretation must stand on the target paragraph.
        let now = fact("onset")?;
        // Observed flooding and a prediction can coexist in the same paragraph.
        let later = fact("future")?;
        // A routine list cannot also be direct evidence of an event.
        let geography = fact("geography")?;
        // An explicit withdrawal cannot silently cancel another passage's forecast.
        let withdrawn = fact("withdrawn")?;
        // Disagreement about the scope of a positive claim leaves the forecast open.
        let positive = now == Some(true) || later == Some(true);
        if (positive && geography != Some(false))
            || (geography == Some(true)
                && (fact("observed")? == Some(true) || withdrawn == Some(true)))
        {
            return Ok(("unknown", vec![]));
        }
        if now == Some(true) {
            onset.push(id.as_str());
        }
        if later == Some(true) {
            future.push(id.as_str());
        }
        no_onset &= now == Some(false);
        no_future &= later == Some(false);
        no_withdrawal &= withdrawn == Some(false);
    }
    // Do not reverse a confident required fact from the first assessment.
    Ok(
        if !onset.is_empty() && no_withdrawal && confident(initial_now) != Some(false) {
            ("conditional", onset)
        } else if no_onset
            && !future.is_empty()
            && no_withdrawal
            && confident(initial_future) != Some(false)
        {
            ("anticipated", future)
        } else if no_onset && no_future && confident(initial_future) != Some(true) {
            ("none", vec![])
        } else {
            ("unknown", vec![])
        },
    )
}

/// Recheck only unresolved outlooks, in one complete batch or not at all.
pub(super) async fn review(
    client: &JevClient,
    state: &Value,
    paragraphs: &BTreeMap<String, String>,
    initial_now: (&str, f64),
    initial_future: (&str, f64),
    requests: &mut Requests,
) -> Result<(&'static str, Value), EnrichmentError> {
    // Keep the original state intact for the subsequent observation search.
    let mut context = state.clone();
    context["forecast_rules"] = json!(CONTEXT);
    // Reserve both context limits before making a billable request.
    let shared = serde_json::to_vec(&context)?.len();
    // Each question key has a three-digit paragraph number and a short fact name.
    let mut total = shared;
    // No partial review can establish absence across the entire segment.
    let mut batch = BTreeMap::new();
    for (id, text) in paragraphs {
        for (key, question) in questions(id, text) {
            // Include both quotes, a colon and a separator for each entry.
            let bytes = serde_json::to_vec(&question)?.len() + key.len() + 4;
            total += bytes;
            if total > BATCH_BYTES || shared + bytes > QUESTION_BYTES {
                return Ok(("unknown", json!({"status":"oversize"})));
            }
            batch.insert(key, question);
        }
    }
    // Preserve the raw alternatives even when the paragraph evidence does not resolve the forecast.
    let answers = client.classify(&context, &batch, requests).await?;
    // These source IDs belong only to the archive forecast, never the observed conditions.
    let (outlook, support) = resolve(paragraphs.keys(), &answers, initial_now, initial_future)?;
    Ok((
        outlook,
        json!({"status":"complete", "support":support, "answers":answers}),
    ))
}
