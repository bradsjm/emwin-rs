//! Pinned TypeSafe transport and per-subject request accounting.

use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, time::Duration};

/// Never resolve a moving alias for a calibrated question set.
pub const MODEL: &str = "jev-1.16.0";
/// Separate subject families even when two use identical questions.
pub const PROFILES: [&str; 4] = ["lsr-v1", "ff-w-v1", "to-w-v1", "sv-w-v1"];

/// Keep provider bodies and request credentials out of error reports.
#[derive(Debug, thiserror::Error)]
pub enum EnrichmentError {
    /// An archive failure stops the worker without publishing partial answers.
    #[error("archive access failed ({})", .0.failure_class())]
    Archive(#[from] emwin_db::PersistError),
    /// A subject exceeded its processing budget.
    #[error("classification exceeded 150 seconds")]
    Timeout,
    /// A source failed eligibility checks before inference.
    #[error("ineligible evidence: {0}")]
    Skip(&'static str),
    /// The payload could not be read.
    #[error("archive payload unavailable")]
    Payload,
    /// Configuration failed before any claim.
    #[error("TYPESAFE_API_KEY is missing or blank")]
    MissingKey,
    /// Request setup or connection failed.
    #[error("TypeSafe transport: {0}")]
    Transport(#[from] reqwest::Error),
    /// The provider rejected a request.
    #[error("TypeSafe HTTP {0}")]
    Http(StatusCode, Option<u64>),
    /// The provider did not confirm the requested version.
    #[error("TypeSafe did not return the pinned model {MODEL}")]
    ModelMismatch,
    /// Reject an entire batch rather than returning a partial answer.
    #[error("invalid TypeSafe response: {0}")]
    Invalid(&'static str),
    /// Local serialization failed.
    #[error("cannot encode classification: {0}")]
    Encoding(#[from] serde_json::Error),
}

/// Send full instructions, not just internal question IDs.
#[derive(Serialize, Clone)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Question {
    /// Binary evidence question.
    Noul {
        /// Explicit criterion.
        instructions: String,
    },
    /// Exclusive alternatives with descriptions.
    Choice {
        /// Decision to make.
        instructions: String,
        /// Ordered option vocabulary.
        criteria: BTreeMap<String, String>,
    },
}

/// Keep the provider's raw decision alongside the normalized result.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Answer {
    /// Probability of yes.
    Noul {
        /// Unrounded probability.
        noul: f64,
    },
    /// Probability distribution and separately calibrated confidence.
    Choice {
        /// Winning criterion.
        choice: String,
        /// Confidence in the decision.
        confidence: f64,
        /// Scores for all submitted alternatives.
        probabilities: BTreeMap<String, f64>,
    },
}

impl Answer {
    /// Reject wrong response types, unknown keys and invalid distributions.
    fn matches(&self, question: &Question) -> bool {
        match (self, question) {
            (Self::Noul { noul }, Question::Noul { .. }) => (0.0..=1.0).contains(noul),
            (
                Self::Choice {
                    choice,
                    confidence,
                    probabilities,
                },
                Question::Choice { criteria, .. },
            ) => {
                (0.0..=1.0).contains(confidence)
                    && probabilities.keys().eq(criteria.keys())
                    && probabilities.get(choice).is_some_and(|best| {
                        probabilities
                            .values()
                            .all(|p| (0.0..=1.0).contains(p) && p <= best)
                    })
                    && (probabilities.values().sum::<f64>() - 1.0).abs() <= 0.01
            }
            _ => false,
        }
    }
}

/// Totals for successful requests for a single subject.
#[derive(Default, Debug, Deserialize)]
pub struct Usage {
    /// Billed input tokens.
    pub input_tokens: u32,
    /// Answer tokens.
    pub output_tokens: u32,
}

/// Accumulate exact request bytes in transmission order without retaining text.
#[derive(Default)]
pub struct Requests {
    /// Digest of serialized request bodies.
    digest: Sha256,
    /// Total attempted classifications.
    pub count: u32,
    /// Reported token totals.
    pub usage: Usage,
}

impl Requests {
    /// Finalize a copy for storage without consuming the usage counters.
    pub fn input_sha256(&self) -> String {
        format!("{:x}", self.digest.clone().finalize())
    }
}

/// Hash stable serialized question definitions and decision rules.
pub fn pack_sha256(pack: &impl Serialize) -> Result<String, EnrichmentError> {
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(pack)?)))
}

/// Single connection pool for the worker lifetime.
pub struct JevClient {
    /// Requests never follow redirects with the credential.
    http: Client,
    /// Only tests may select a different origin.
    base: String,
    /// Worker credential, deliberately excluded from Debug.
    key: String,
}

impl JevClient {
    /// Authenticate before opening an archive or reserving work.
    pub async fn connect() -> Result<Self, EnrichmentError> {
        // Do not print environment contents on configuration errors.
        let key = std::env::var("TYPESAFE_API_KEY").unwrap_or_default();
        Self::start("https://api.typesafe.ai", &key, Duration::from_secs(10)).await
    }

    /// Validate access without relying on the presence of version IDs in discovery.
    async fn start(base: &str, key: &str, timeout: Duration) -> Result<Self, EnrichmentError> {
        if key.trim().is_empty() {
            return Err(EnrichmentError::MissingKey);
        }
        // Apply the same transport policy to discovery and classification.
        let client = Self {
            http: Client::builder()
                .timeout(timeout)
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            base: base.to_owned(),
            key: key.trim().to_owned(),
        };
        // An authenticated list may contain aliases only.
        let list = client
            .send(client.http.get(format!("{base}/v1/models")))
            .await?;
        if !list["models"].is_array() {
            return Err(EnrichmentError::Invalid("models array"));
        }
        Ok(client)
    }

    /// Allow tests to use the production flow with synthetic credentials.
    #[cfg(test)]
    pub(crate) async fn local(server: &wiremock::MockServer) -> Self {
        Self::start(&server.uri(), "stub", Duration::from_secs(2))
            .await
            .expect("authenticate against loopback")
    }

    /// Check status before decoding, never including an error body in diagnostics.
    async fn send(&self, request: RequestBuilder) -> Result<Value, EnrichmentError> {
        // All requests target the same trusted origin.
        let response: Response = request.bearer_auth(&self.key).send().await?;
        if response.status() != StatusCode::OK {
            // Respect the provider's retry interval in seconds.
            let delay = response.headers().get("retry-after").and_then(|h| {
                // Retry-After permits seconds or an absolute HTTP date.
                let value = h.to_str().ok()?;
                value.parse().ok().or_else(|| {
                    // Round the remaining time up to the next second.
                    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
                    u64::try_from(date.timestamp() - chrono::Utc::now().timestamp()).ok()
                })
            });
            return Err(EnrichmentError::Http(response.status(), delay));
        }
        serde_json::from_slice(&response.bytes().await?)
            .map_err(|_| EnrichmentError::Invalid("JSON"))
    }

    /// Validate every answer against its originating request before returning any.
    pub async fn classify(
        &self,
        state: &Value,
        questions: &BTreeMap<String, Question>,
        requests: &mut Requests,
    ) -> Result<BTreeMap<String, Answer>, EnrichmentError> {
        // Hash exactly what goes on the wire.
        let body = serde_json::to_vec(&json!({"model":MODEL,"state":state,"questions":questions}))?;
        requests.count += 1;
        requests.digest.update(&body);
        // Check the model before decoding any answers, including on subsequent passes.
        let mut response = self
            .send(
                self.http
                    .post(format!("{}/v1/systemone", self.base))
                    .header("content-type", "application/json")
                    .body(body),
            )
            .await?;
        if response["model"] != MODEL {
            return Err(EnrichmentError::ModelMismatch);
        }
        // Unsigned token counts reject negative usage.
        let usage: Usage = serde_json::from_value(response["usage"].take())
            .map_err(|_| EnrichmentError::Invalid("usage"))?;
        requests.usage.input_tokens = requests
            .usage
            .input_tokens
            .checked_add(usage.input_tokens)
            .ok_or(EnrichmentError::Invalid("input tokens"))?;
        requests.usage.output_tokens = requests
            .usage
            .output_tokens
            .checked_add(usage.output_tokens)
            .ok_or(EnrichmentError::Invalid("output tokens"))?;
        // Map by key rather than relying on response order.
        let answers: BTreeMap<String, Answer> = serde_json::from_value(response["answers"].take())
            .map_err(|_| EnrichmentError::Invalid("answer format"))?;
        if answers.len() != questions.len()
            || !questions
                .iter()
                .all(|(id, q)| answers.get(id).is_some_and(|a| a.matches(q)))
        {
            return Err(EnrichmentError::Invalid("answer keys, types or scores"));
        }
        Ok(answers)
    }
}

#[cfg(test)]
pub(crate) mod tests;
