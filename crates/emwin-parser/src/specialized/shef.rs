//! Parsing for SHEF observation messages (`RR6`, `RR7`, `RRA`, `RRM`, `RRS`).

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use serde::Serialize;

use crate::ProductParseIssue;

/// Parsed SHEF observation bulletin.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShefBulletin {
    /// Parameter observations in source order.
    pub observations: Vec<ShefObservation>,
}

/// SHEF encoding that produced an observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ShefFormat {
    /// Single-station multiple-parameter `.A` statement.
    A,
    /// Multiple-station header-driven `.B` block.
    B,
    /// Single-station evenly spaced `.E` series.
    E,
}

/// SHEF data value preserving measured, trace, and missing states.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShefValue {
    /// Numeric measured value in the parameter's default units.
    Measured {
        /// Numeric value as encoded after any documented precipitation scaling.
        value: f64,
    },
    /// Trace precipitation value.
    Trace,
    /// Explicit missing data marker.
    Missing,
}

/// One parameter observation parsed from a SHEF statement.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShefObservation {
    /// SHEF location identifier.
    pub station: String,
    /// Encoding form that produced this observation.
    pub format: ShefFormat,
    /// Observation timestamp in UTC RFC 3339 when the time and zone resolve.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<String>,
    /// Source date, optional zone, and time control text.
    pub raw_time: String,
    /// Explicit time zone designator when present; absence means UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
    /// Parameter code as written (two to seven characters).
    pub parameter: String,
    /// Two-character physical element code.
    pub physical_element: String,
    /// Parsed data value state.
    pub value: ShefValue,
    /// Exact source value token.
    pub raw_value: String,
    /// Default unit name for the physical element and unit system when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units: Option<String>,
    /// Explicit SHEF units code (`E` or `S`) when set by a `DU` element.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub units_code: Option<String>,
    /// Value qualifier or active data string qualifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qualifier: Option<String>,
    /// Complete source line.
    pub raw: String,
}

/// Time zone and formatting state shared while decoding one SHEF statement.
#[derive(Debug, Clone)]
struct TimeState {
    /// Current calendar date when the header date was valid.
    date: Option<NaiveDate>,
    /// Current observation time; defaults to 12:00 UTC per SHEF rules.
    time: NaiveTime,
    /// Explicit time zone designator; absence defaults to UTC.
    zone: Option<String>,
    /// Explicit units code (`E` or `S`) when changed by `DU`.
    units_code: Option<String>,
    /// Active data string qualifier when set by `DQ`.
    qualifier: Option<String>,
    /// Header or redefined date token for raw time preservation.
    raw_date: String,
    /// Latest time control token for raw time preservation.
    time_text: String,
}

impl TimeState {
    /// Builds default state with the SHEF UTC 12:00 time default.
    fn new(date_token: &str, date: Option<NaiveDate>, zone: Option<String>) -> Self {
        Self {
            date,
            time: NaiveTime::from_hms_opt(12, 0, 0).expect("valid SHEF default time"),
            zone,
            units_code: None,
            qualifier: None,
            raw_date: date_token.to_string(),
            time_text: String::new(),
        }
    }

    /// Returns the source time description in stable token order.
    fn raw_time(&self) -> String {
        let mut parts = vec![self.raw_date.clone()];
        if let Some(zone) = &self.zone {
            parts.push(zone.clone());
        }
        if !self.time_text.is_empty() {
            parts.push(self.time_text.clone());
        }
        parts.join(" ")
    }

    /// Converts the state to UTC when the zone is default, `Z`, `UTC`, or `GMT`.
    fn observed_at(&self) -> Option<String> {
        if !self.zone_is_utc() {
            return None;
        }
        let date = self.date?;
        Some(NaiveDateTime::new(date, self.time).and_utc().to_rfc3339())
    }

    /// Checks whether the explicit zone designator denotes UTC.
    fn zone_is_utc(&self) -> bool {
        match &self.zone {
            None => true,
            Some(zone) => matches!(zone.to_ascii_uppercase().as_str(), "Z" | "UTC" | "GMT"),
        }
    }
}

/// Parsed `.E` interval specification.
#[derive(Debug, Clone, Copy)]
struct ShefInterval {
    /// Interval unit letter: seconds, minutes, hours, or days.
    unit: char,
    /// Signed interval amount in unit steps.
    amount: i64,
}

impl ShefInterval {
    /// Returns the signed time delta for a zero-based series index.
    fn delta(self, index: usize) -> Option<Duration> {
        let total = self.amount.checked_mul(i64::try_from(index).ok()?)?;
        let seconds = match self.unit {
            'S' => total,
            'N' => total.checked_mul(60)?,
            'H' => total.checked_mul(3600)?,
            'D' => total.checked_mul(86_400)?,
            _ => return None,
        };
        Some(Duration::seconds(seconds))
    }
}

/// Parameter column with the state snapshot active in a `.B` header.
#[derive(Debug, Clone)]
struct ParamSpec {
    /// Parameter code for this column.
    code: String,
    /// Time, units, and qualifier state copied at this column position.
    state: TimeState,
}

/// Detects supported statement formats, `.END`, or unsupported designators.
enum FormatParse {
    /// Supported `.A`, `.B`, or `.E` statement designator.
    Supported(ShefFormat),
    /// `.END` block terminator.
    End,
    /// Unsupported revision, continuation, or unknown designator.
    Unsupported(String),
}

/// Parses SHEF `.A`, `.B`, and `.E` statements and preserves rejection issues.
pub(crate) fn parse_shef_bulletin(
    text: &str,
    reference_time: DateTime<Utc>,
) -> (Option<ShefBulletin>, Vec<ProductParseIssue>) {
    let normalized = text.replace('\r', "");
    let lines: Vec<&str> = normalized.lines().collect();
    let mut observations = Vec::new();
    let mut issues = Vec::new();
    let mut index = 0;

    while index < lines.len() {
        let raw_line = lines[index];
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with(':') {
            index += 1;
            continue;
        }
        if !trimmed.starts_with('.') {
            index += 1;
            continue;
        }
        match parse_format(trimmed) {
            FormatParse::End => {
                index += 1;
            }
            FormatParse::Unsupported(reason) => {
                issues.push(shef_issue("unsupported_shef_encoding", reason, trimmed));
                index += 1;
            }
            FormatParse::Supported(ShefFormat::A) => {
                parse_a_statement(trimmed, reference_time, &mut observations, &mut issues);
                index += 1;
            }
            FormatParse::Supported(ShefFormat::E) => {
                parse_e_statement(trimmed, reference_time, &mut observations, &mut issues);
                index += 1;
            }
            FormatParse::Supported(ShefFormat::B) => {
                let header_line = trimmed;
                let (parameters, _header_state) =
                    parse_b_header(header_line, reference_time, &mut issues);
                index += 1;
                let mut terminated = false;
                while index < lines.len() {
                    let body_raw = lines[index];
                    let body_trimmed = body_raw.trim();
                    if body_trimmed.is_empty() || body_trimmed.starts_with(':') {
                        index += 1;
                        continue;
                    }
                    if body_trimmed.starts_with('.') {
                        match parse_format(body_trimmed) {
                            FormatParse::End => {
                                terminated = true;
                                index += 1;
                                break;
                            }
                            FormatParse::Supported(_) => {
                                issues.push(shef_issue(
                                    "missing_shef_terminator",
                                    "SHEF `.B` block is missing the `.END` terminator",
                                    header_line,
                                ));
                                break;
                            }
                            FormatParse::Unsupported(reason) => {
                                issues.push(shef_issue(
                                    "unsupported_shef_encoding",
                                    reason,
                                    body_trimmed,
                                ));
                                issues.push(shef_issue(
                                    "missing_shef_terminator",
                                    "SHEF `.B` block is missing the `.END` terminator",
                                    header_line,
                                ));
                                index += 1;
                                break;
                            }
                        }
                    }
                    let code_part = body_trimmed.split(':').next().unwrap_or("").trim();
                    parse_b_body_line(
                        code_part,
                        body_trimmed,
                        &parameters,
                        reference_time,
                        &mut observations,
                        &mut issues,
                    );
                    index += 1;
                }
                if !terminated && index >= lines.len() {
                    issues.push(shef_issue(
                        "missing_shef_terminator",
                        "SHEF `.B` block is missing the `.END` terminator",
                        header_line,
                    ));
                }
            }
        }
    }

    let bulletin = (!observations.is_empty()).then_some(ShefBulletin { observations });
    (bulletin, issues)
}

/// Decodes the statement designator without guessing revisions or continuations.
fn parse_format(line: &str) -> FormatParse {
    let Some(rest) = line.trim_start().strip_prefix('.') else {
        return FormatParse::Unsupported("SHEF line is missing the format designator".to_string());
    };
    let upper = rest.to_ascii_uppercase();
    if upper == "END" || upper.starts_with("END ") {
        return FormatParse::End;
    }
    let Some(first) = rest.chars().next() else {
        return FormatParse::Unsupported("SHEF line is missing the format designator".to_string());
    };
    let second = rest.chars().nth(1);
    if second.is_some_and(|ch| !ch.is_ascii_whitespace()) {
        let designator = rest.split_whitespace().next().unwrap_or(rest);
        return FormatParse::Unsupported(format!(
            "unsupported SHEF format designator `.{designator}`"
        ));
    }
    let format = match first.to_ascii_uppercase() {
        'A' => ShefFormat::A,
        'B' => ShefFormat::B,
        'E' => ShefFormat::E,
        _ => {
            let designator = rest.split_whitespace().next().unwrap_or(rest);
            return FormatParse::Unsupported(format!(
                "unsupported SHEF format designator `.{designator}`"
            ));
        }
    };
    FormatParse::Supported(format)
}

/// Parses a `.A` statement into observations.
fn parse_a_statement(
    line: &str,
    reference_time: DateTime<Utc>,
    observations: &mut Vec<ShefObservation>,
    issues: &mut Vec<ProductParseIssue>,
) {
    let raw_line = line.trim();
    let code_part = raw_line.split(':').next().unwrap_or("").trim();
    let Some(rest) = strip_statement_prefix(code_part, b'A') else {
        return;
    };
    let (station_token, rest) = split_token(rest.trim_start());
    let station = station_token.to_ascii_uppercase();
    if !is_valid_locid(&station) {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.A` statement has an invalid location identifier",
            raw_line,
        ));
        return;
    }
    let (date_token, rest) = split_token(rest);
    if date_token.is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.A` statement is missing the date field",
            raw_line,
        ));
        return;
    }
    let date = parse_date_token(date_token, reference_time);
    if date.is_none() {
        issues.push(shef_issue(
            "invalid_shef_date",
            format!("could not parse SHEF date `{date_token}`"),
            raw_line,
        ));
    }
    let (zone, data_string) = extract_optional_zone(rest.trim_start());
    let mut state = TimeState::new(&date_token.to_ascii_uppercase(), date, zone);
    if !state.zone_is_utc() {
        issues.push(shef_issue(
            "unsupported_shef_time_zone",
            format!(
                "SHEF time zone `{}` is not converted to UTC",
                state.zone.as_deref().unwrap_or_default()
            ),
            raw_line,
        ));
    }
    if data_string.trim().is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.A` statement is missing the data string",
            raw_line,
        ));
        return;
    }
    for element in data_string.split('/') {
        let element = element.trim();
        if element.is_empty() {
            continue;
        }
        if is_control_element(element) {
            match apply_control(&element.to_ascii_uppercase(), &mut state, reference_time) {
                Ok(_) => {}
                Err(message) => {
                    issues.push(shef_issue("invalid_shef_time_element", message, raw_line))
                }
            }
            continue;
        }
        let mut parts = element.split_whitespace();
        let Some(parameter_token) = parts.next() else {
            continue;
        };
        let parameter = parameter_token.to_ascii_uppercase();
        let Some(raw_value) = parts.next() else {
            issues.push(shef_issue(
                "invalid_shef_value",
                format!("SHEF parameter `{parameter}` is missing a value"),
                raw_line,
            ));
            continue;
        };
        if parts.next().is_some() {
            issues.push(shef_issue(
                "invalid_shef_value",
                format!("SHEF parameter `{parameter}` has an unsupported value token"),
                raw_line,
            ));
            continue;
        }
        if !is_parameter_code(&parameter) {
            issues.push(shef_issue(
                "invalid_shef_statement",
                format!("SHEF `.A` element `{element}` is not a parameter and value pair"),
                raw_line,
            ));
            continue;
        }
        match parse_shef_value(raw_value, &parameter, state.qualifier.as_deref()) {
            Ok((value, raw_value, qualifier)) => {
                observations.push(build_observation(
                    &station,
                    ShefFormat::A,
                    &state,
                    &parameter,
                    value,
                    raw_value,
                    qualifier,
                    raw_line,
                ));
            }
            Err(message) => issues.push(shef_issue(
                "invalid_shef_value",
                format!("SHEF parameter `{parameter}` has an invalid value: {message}"),
                raw_line,
            )),
        }
    }
}

/// Parses an `.E` statement into evenly spaced observations.
fn parse_e_statement(
    line: &str,
    reference_time: DateTime<Utc>,
    observations: &mut Vec<ShefObservation>,
    issues: &mut Vec<ProductParseIssue>,
) {
    let raw_line = line.trim();
    let code_part = raw_line.split(':').next().unwrap_or("").trim();
    let Some(rest) = strip_statement_prefix(code_part, b'E') else {
        return;
    };
    let (station_token, rest) = split_token(rest.trim_start());
    let station = station_token.to_ascii_uppercase();
    if !is_valid_locid(&station) {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.E` statement has an invalid location identifier",
            raw_line,
        ));
        return;
    }
    let (date_token, rest) = split_token(rest);
    if date_token.is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.E` statement is missing the date field",
            raw_line,
        ));
        return;
    }
    let date = parse_date_token(date_token, reference_time);
    if date.is_none() {
        issues.push(shef_issue(
            "invalid_shef_date",
            format!("could not parse SHEF date `{date_token}`"),
            raw_line,
        ));
    }
    let (zone, data_string) = extract_optional_zone(rest.trim_start());
    let mut state = TimeState::new(&date_token.to_ascii_uppercase(), date, zone);
    if !state.zone_is_utc() {
        issues.push(shef_issue(
            "unsupported_shef_time_zone",
            format!(
                "SHEF time zone `{}` is not converted to UTC",
                state.zone.as_deref().unwrap_or_default()
            ),
            raw_line,
        ));
    }
    if data_string.trim().is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.E` statement is missing the data string",
            raw_line,
        ));
        return;
    }
    let mut parameter: Option<String> = None;
    let mut interval: Option<ShefInterval> = None;
    let mut base_state: Option<TimeState> = None;
    let mut value_count = 0usize;
    for element in data_string.split('/') {
        let element = element.trim();
        if element.is_empty() {
            continue;
        }
        if is_control_element(element) {
            let upper = element.to_ascii_uppercase();
            if upper.starts_with("DI") {
                match parse_interval(&upper) {
                    Ok(parsed) => interval = Some(parsed),
                    Err(message) => {
                        issues.push(shef_issue("invalid_shef_time_element", message, raw_line))
                    }
                }
            } else {
                match apply_control(&upper, &mut state, reference_time) {
                    Ok(_) => {}
                    Err(message) => {
                        issues.push(shef_issue("invalid_shef_time_element", message, raw_line))
                    }
                }
            }
            continue;
        }
        if parameter.is_none() {
            let candidate = element.to_ascii_uppercase();
            if is_parameter_code(&candidate) && !element.contains(char::is_whitespace) {
                parameter = Some(candidate);
                continue;
            }
            issues.push(shef_issue(
                "invalid_shef_statement",
                format!("SHEF `.E` element `{element}` is not a parameter or control"),
                raw_line,
            ));
            return;
        }
        let Some(parameter_code) = parameter.as_deref() else {
            return;
        };
        let Some(interval_spec) = interval else {
            issues.push(shef_issue(
                "missing_shef_interval",
                "SHEF `.E` statement is missing the required `DI` interval",
                raw_line,
            ));
            return;
        };
        let base = base_state.get_or_insert_with(|| state.clone());
        let value_state = state_with_offset(base, interval_spec, value_count);
        match parse_shef_value(element, parameter_code, value_state.qualifier.as_deref()) {
            Ok((value, raw_value, qualifier)) => {
                observations.push(build_observation(
                    &station,
                    ShefFormat::E,
                    &value_state,
                    parameter_code,
                    value,
                    raw_value,
                    qualifier,
                    raw_line,
                ));
            }
            Err(message) => issues.push(shef_issue(
                "invalid_shef_value",
                format!("SHEF parameter `{parameter_code}` has an invalid value: {message}"),
                raw_line,
            )),
        }
        value_count += 1;
    }
    if parameter.is_none() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.E` statement is missing a parameter code",
            raw_line,
        ));
    } else if value_count == 0 {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.E` statement has no data values",
            raw_line,
        ));
    }
}

/// Parses a `.B` header and returns parameter snapshots plus final header state.
fn parse_b_header(
    line: &str,
    reference_time: DateTime<Utc>,
    issues: &mut Vec<ProductParseIssue>,
) -> (Vec<ParamSpec>, TimeState) {
    let raw_line = line.trim();
    let code_part = raw_line.split(':').next().unwrap_or("").trim();
    let Some(rest) = strip_statement_prefix(code_part, b'B') else {
        return (Vec::new(), TimeState::new("", None, None));
    };
    let (source_token, rest) = split_token(rest.trim_start());
    let source = source_token.to_ascii_uppercase();
    if !is_valid_locid(&source) {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.B` header has an invalid message source identifier",
            raw_line,
        ));
        return (Vec::new(), TimeState::new("", None, None));
    }
    let (date_token, rest) = split_token(rest);
    if date_token.is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.B` header is missing the date field",
            raw_line,
        ));
        return (Vec::new(), TimeState::new("", None, None));
    }
    let date = parse_date_token(date_token, reference_time);
    if date.is_none() {
        issues.push(shef_issue(
            "invalid_shef_date",
            format!("could not parse SHEF date `{date_token}`"),
            raw_line,
        ));
    }
    let (zone, control_string) = extract_optional_zone(rest.trim_start());
    let mut state = TimeState::new(&date_token.to_ascii_uppercase(), date, zone);
    if !state.zone_is_utc() {
        issues.push(shef_issue(
            "unsupported_shef_time_zone",
            format!(
                "SHEF time zone `{}` is not converted to UTC",
                state.zone.as_deref().unwrap_or_default()
            ),
            raw_line,
        ));
    }
    let mut parameters = Vec::new();
    if control_string.trim().is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.B` header is missing parameter codes",
            raw_line,
        ));
        return (parameters, state);
    }
    for element in control_string.split('/') {
        let element = element.trim();
        if element.is_empty() {
            continue;
        }
        if is_control_element(element) {
            match apply_control(&element.to_ascii_uppercase(), &mut state, reference_time) {
                Ok(_) => {}
                Err(message) => {
                    issues.push(shef_issue("invalid_shef_time_element", message, raw_line))
                }
            }
            continue;
        }
        let candidate = element.to_ascii_uppercase();
        if !element.contains(char::is_whitespace) && is_parameter_code(&candidate) {
            parameters.push(ParamSpec {
                code: candidate,
                state: state.clone(),
            });
        } else {
            issues.push(shef_issue(
                "invalid_shef_statement",
                format!("SHEF `.B` header element `{element}` is not a parameter code"),
                raw_line,
            ));
        }
    }
    if parameters.is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.B` header is missing parameter codes",
            raw_line,
        ));
    }
    (parameters, state)
}

/// Parses one `.B` body line, including packed comma-separated groups.
fn parse_b_body_line(
    code_part: &str,
    raw_line: &str,
    parameters: &[ParamSpec],
    reference_time: DateTime<Utc>,
    observations: &mut Vec<ShefObservation>,
    issues: &mut Vec<ProductParseIssue>,
) {
    if code_part.trim().is_empty() || parameters.is_empty() {
        return;
    }
    for group in code_part.split(',') {
        let group = group.trim();
        if group.is_empty() {
            continue;
        }
        if let Err(message) =
            parse_b_group(group, raw_line, parameters, reference_time, observations)
        {
            issues.push(shef_issue("invalid_shef_body_row", message, raw_line));
        }
    }
}

/// Parses one station group within a `.B` body line.
fn parse_b_group(
    group: &str,
    raw_line: &str,
    parameters: &[ParamSpec],
    reference_time: DateTime<Utc>,
    observations: &mut Vec<ShefObservation>,
) -> Result<(), String> {
    let (station_token, rest) = split_token(group);
    let station = station_token.to_ascii_uppercase();
    if !is_valid_locid(&station) {
        return Err(format!(
            "SHEF `.B` row has an invalid location identifier `{station_token}`"
        ));
    }
    let mut rest = rest.trim_start();
    // Each station group may override several date/data controls before its values.
    let mut override_controls = Vec::new();
    loop {
        // Read the next control candidate up to the whitespace or slash delimiter.
        let end = rest
            .find(|ch: char| ch.is_whitespace() || ch == '/')
            .unwrap_or(rest.len());
        // Only leading date/data controls are overrides; values terminate the scan.
        let control = rest.get(..end).unwrap_or("").trim();
        if !is_control_element(control) {
            break;
        }
        override_controls.push(control.to_ascii_uppercase());
        rest = rest.get(end..).unwrap_or("").trim_start();
        if let Some(after_slash) = rest.strip_prefix('/') {
            rest = after_slash.trim_start();
        }
    }
    if rest.is_empty() {
        return Err("SHEF `.B` row is missing data values".to_string());
    }
    let mut tokens: Vec<&str> = rest.split('/').map(str::trim).collect();
    if tokens.len() > parameters.len() {
        if tokens[parameters.len()..]
            .iter()
            .all(|token| token.is_empty())
        {
            tokens.truncate(parameters.len());
        } else {
            return Err("SHEF `.B` row has more values than header parameters".to_string());
        }
    }
    for (value_token, parameter) in tokens.iter().zip(parameters.iter()) {
        if value_token.is_empty() {
            continue;
        }
        let mut state = parameter.state.clone();
        for control in &override_controls {
            apply_control(control, &mut state, reference_time)?;
        }
        let (value, raw_value, qualifier) =
            parse_shef_value(value_token, &parameter.code, state.qualifier.as_deref())?;
        observations.push(build_observation(
            &station,
            ShefFormat::B,
            &state,
            &parameter.code,
            value,
            raw_value,
            qualifier,
            raw_line,
        ));
    }
    Ok(())
}

/// Builds one typed observation from a parameter value and state snapshot.
#[allow(clippy::too_many_arguments)]
fn build_observation(
    station: &str,
    format: ShefFormat,
    state: &TimeState,
    parameter: &str,
    value: ShefValue,
    raw_value: &str,
    qualifier: Option<String>,
    raw_line: &str,
) -> ShefObservation {
    let physical_element = parameter.get(..2).unwrap_or(parameter).to_string();
    let effective_units_code = state.units_code.clone();
    ShefObservation {
        station: station.to_string(),
        format,
        observed_at: state.observed_at(),
        raw_time: state.raw_time(),
        time_zone: state.zone.clone(),
        parameter: parameter.to_string(),
        units: default_units(&physical_element, effective_units_code.as_deref())
            .map(str::to_string),
        physical_element,
        value,
        raw_value: raw_value.to_string(),
        units_code: effective_units_code,
        qualifier,
        raw: raw_line.trim().to_string(),
    }
}

/// Applies one SHEF control element to the mutable decoding state.
fn apply_control(
    token: &str,
    state: &mut TimeState,
    reference_time: DateTime<Utc>,
) -> Result<Option<ShefInterval>, String> {
    let bytes = token.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'D' {
        return Err(format!("invalid SHEF control element `{token}`"));
    }
    let kind = bytes[1] as char;
    let rest = token.get(2..).unwrap_or("");
    match kind {
        'S' => {
            let seconds = parse_digits(rest, 2)?;
            state.set_time_parts(None, None, Some(seconds))?;
            state.time_text = token.to_string();
            Ok(None)
        }
        'N' => {
            if rest.len() == 2 {
                let minutes = parse_digits(rest, 2)?;
                state.set_time_parts(None, Some(minutes), Some(0))?;
            } else if rest.len() == 4 {
                let minutes = parse_digits(rest.get(..2).unwrap_or(""), 2)?;
                let seconds = parse_digits(rest.get(2..).unwrap_or(""), 2)?;
                state.set_time_parts(None, Some(minutes), Some(seconds))?;
            } else {
                return Err(format!("invalid SHEF minute element `{token}`"));
            }
            state.time_text = token.to_string();
            Ok(None)
        }
        'H' => {
            let (hour, minute, second) = parse_clock(rest)?;
            state.set_clock(hour, minute, second)?;
            state.time_text = token.to_string();
            Ok(None)
        }
        'D' => {
            let day = parse_digits(rest, 2)?;
            let date = state
                .date
                .ok_or_else(|| "SHEF day element has no base date".to_string())?;
            let next = NaiveDate::from_ymd_opt(date.year(), date.month(), day)
                .ok_or_else(|| format!("invalid SHEF day `{token}`"))?;
            state.date = Some(next);
            state.raw_date = token.to_string();
            Ok(None)
        }
        'M' => {
            if rest.len() == 2 {
                let month = parse_digits(rest, 2)?;
                let date = state
                    .date
                    .ok_or_else(|| "SHEF month element has no base date".to_string())?;
                state.date = Some(
                    NaiveDate::from_ymd_opt(date.year(), month, date.day())
                        .ok_or_else(|| format!("invalid SHEF month `{token}`"))?,
                );
            } else if rest.len() == 4 {
                let month = parse_digits(rest.get(..2).unwrap_or(""), 2)?;
                let day = parse_digits(rest.get(2..).unwrap_or(""), 2)?;
                let year = state
                    .date
                    .map(|date| date.year())
                    .unwrap_or_else(|| reference_time.year());
                let next = nearest_date_for_year(year, month, day, reference_time)
                    .ok_or_else(|| format!("invalid SHEF month and day `{token}`"))?;
                state.date = Some(next);
            } else {
                return Err(format!("invalid SHEF month element `{token}`"));
            }
            state.raw_date = token.to_string();
            Ok(None)
        }
        'Y' => {
            apply_year_control(token, rest, state, reference_time)?;
            Ok(None)
        }
        'T' => {
            apply_century_control(token, rest, state, reference_time)?;
            Ok(None)
        }
        'J' => Err(format!("unsupported SHEF Julian date element `{token}`")),
        'C' => Ok(None),
        'U' => {
            if rest.len() == 1 && matches!(rest.as_bytes()[0], b'E' | b'S') {
                state.units_code = Some(rest.to_string());
                Ok(None)
            } else {
                Err(format!("invalid SHEF units element `{token}`"))
            }
        }
        'Q' => {
            if rest.len() == 1 && rest.as_bytes()[0].is_ascii_uppercase() {
                state.qualifier = (rest != "Z").then(|| rest.to_string());
                Ok(None)
            } else {
                Err(format!("invalid SHEF qualifier element `{token}`"))
            }
        }
        'V' => Ok(None),
        'I' => parse_interval(token).map(Some),
        'R' => apply_relative(rest, state).map(|_| None),
        _ => Err(format!("unsupported SHEF control element `{token}`")),
    }
}

/// Applies a SHEF `DY` year control in every documented digit form.
fn apply_year_control(
    token: &str,
    rest: &str,
    state: &mut TimeState,
    reference_time: DateTime<Utc>,
) -> Result<(), String> {
    // Documented forms are yy, yymm, yymmdd, yymmddhh, and yymmddhhnn.
    if !matches!(rest.len(), 2 | 4 | 6 | 8 | 10) || !rest.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(format!("invalid SHEF year element `{token}`"));
    }
    // Unspecified lower date components carry over from the current state date.
    let base = state.date.unwrap_or_else(|| reference_time.date_naive());
    // The leading two digits are the year suffix.
    let year_suffix = parse_digits(rest.get(..2).unwrap_or(""), 2)
        .map_err(|_| format!("invalid SHEF year element `{token}`"))?;
    // Month changes when the token includes month digits.
    let month = if rest.len() >= 4 {
        parse_digits(rest.get(2..4).unwrap_or(""), 2)
            .map_err(|_| format!("invalid SHEF year element `{token}`"))?
    } else {
        base.month()
    };
    // Day changes when the token includes day digits.
    let day = if rest.len() >= 6 {
        parse_digits(rest.get(4..6).unwrap_or(""), 2)
            .map_err(|_| format!("invalid SHEF year element `{token}`"))?
    } else {
        base.day()
    };
    // Resolve the year suffix against the century nearest the reference year.
    let date = resolve_two_digit_year_date(year_suffix, month, day, reference_time)
        .ok_or_else(|| format!("invalid SHEF year and date `{token}`"))?;
    // Hour and minute are present only in the longer documented forms.
    let clock = if rest.len() >= 8 {
        // Hour digits replace the observation hour.
        let hour = parse_digits(rest.get(6..8).unwrap_or(""), 2)
            .map_err(|_| format!("invalid SHEF year element `{token}`"))?;
        // Minute digits apply to the ten-digit form; otherwise minutes reset to zero.
        let minute = if rest.len() == 10 {
            parse_digits(rest.get(8..10).unwrap_or(""), 2)
                .map_err(|_| format!("invalid SHEF year element `{token}`"))?
        } else {
            0
        };
        Some((hour, minute))
    } else {
        None
    };
    apply_date_state(state, date, clock, token)
}

/// Applies a SHEF `DT` century control in every documented digit form.
fn apply_century_control(
    token: &str,
    rest: &str,
    state: &mut TimeState,
    reference_time: DateTime<Utc>,
) -> Result<(), String> {
    // Documented forms are cc, ccyy, ccyymmdd, ccyymmddhh, and ccyymmddhhnn.
    if !matches!(rest.len(), 2 | 4 | 8 | 10 | 12) || !rest.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(format!("invalid SHEF century element `{token}`"));
    }
    // Century values outside the SHEF range are invalid.
    let century = i32::try_from(
        parse_digits(rest.get(..2).unwrap_or(""), 2)
            .map_err(|_| format!("invalid SHEF century element `{token}`"))?,
    )
    .map_err(|_| format!("invalid SHEF century element `{token}`"))?;
    if !(17..=21).contains(&century) {
        return Err(format!("invalid SHEF century `{token}`"));
    }
    // Unspecified lower date components carry over from the current state date.
    let base = state.date.unwrap_or_else(|| reference_time.date_naive());
    // Year digits follow the century in four-digit and longer forms.
    let year_suffix = if rest.len() >= 4 {
        i32::try_from(
            parse_digits(rest.get(2..4).unwrap_or(""), 2)
                .map_err(|_| format!("invalid SHEF century element `{token}`"))?,
        )
        .map_err(|_| format!("invalid SHEF century element `{token}`"))?
    } else {
        base.year().rem_euclid(100)
    };
    // Complete year combines the explicit century and year suffix.
    let year = century * 100 + year_suffix;
    // Month comes from the token only in the full date forms.
    let month = if rest.len() >= 8 {
        parse_digits(rest.get(4..6).unwrap_or(""), 2)
            .map_err(|_| format!("invalid SHEF century element `{token}`"))?
    } else {
        base.month()
    };
    // Day comes from the token only in the full date forms.
    let day = if rest.len() >= 8 {
        parse_digits(rest.get(6..8).unwrap_or(""), 2)
            .map_err(|_| format!("invalid SHEF century element `{token}`"))?
    } else {
        base.day()
    };
    // Validate the complete calendar date.
    let date = NaiveDate::from_ymd_opt(year, month, day)
        .ok_or_else(|| format!("invalid SHEF century date `{token}`"))?;
    // Hour and minute are present only in the longer documented forms.
    let clock = if rest.len() >= 10 {
        // Hour digits replace the observation hour.
        let hour = parse_digits(rest.get(8..10).unwrap_or(""), 2)
            .map_err(|_| format!("invalid SHEF century element `{token}`"))?;
        // Minute digits apply to the twelve-digit form; otherwise minutes reset to zero.
        let minute = if rest.len() == 12 {
            parse_digits(rest.get(10..12).unwrap_or(""), 2)
                .map_err(|_| format!("invalid SHEF century element `{token}`"))?
        } else {
            0
        };
        Some((hour, minute))
    } else {
        None
    };
    apply_date_state(state, date, clock, token)
}

/// Applies a resolved date and optional clock as one atomic state update.
fn apply_date_state(
    state: &mut TimeState,
    date: NaiveDate,
    clock: Option<(u32, u32)>,
    raw_date: &str,
) -> Result<(), String> {
    // Work on a copy so invalid clock values leave the state unchanged.
    let mut next = state.clone();
    next.date = Some(date);
    if let Some((hour, minute)) = clock {
        next.set_clock(hour, minute, 0)?;
    }
    next.raw_date = raw_date.to_string();
    *state = next;
    Ok(())
}

/// Applies a date-relative control such as `DRH-12`.
fn apply_relative(rest: &str, state: &mut TimeState) -> Result<(), String> {
    let mut chars = rest.chars();
    let unit = chars
        .next()
        .ok_or_else(|| "SHEF relative date element is missing a unit".to_string())?;
    let amount_text = chars.as_str();
    let amount = amount_text
        .parse::<i64>()
        .map_err(|_| format!("invalid SHEF relative date amount `{rest}`"))?;
    let seconds = match unit {
        'S' => amount,
        'N' => amount
            .checked_mul(60)
            .ok_or_else(|| "SHEF relative date overflow".to_string())?,
        'H' => amount
            .checked_mul(3600)
            .ok_or_else(|| "SHEF relative date overflow".to_string())?,
        'D' => amount
            .checked_mul(86_400)
            .ok_or_else(|| "SHEF relative date overflow".to_string())?,
        _ => return Err(format!("unsupported SHEF relative date unit `{unit}`")),
    };
    let date = state
        .date
        .ok_or_else(|| "SHEF relative date element has no base date".to_string())?;
    let shifted = NaiveDateTime::new(date, state.time)
        .checked_add_signed(Duration::seconds(seconds))
        .ok_or_else(|| "SHEF relative date overflow".to_string())?;
    state.date = Some(shifted.date());
    state.time = shifted.time();
    Ok(())
}

impl TimeState {
    /// Updates selected time components while keeping unmentioned values.
    fn set_time_parts(
        &mut self,
        hour: Option<u32>,
        minute: Option<u32>,
        second: Option<u32>,
    ) -> Result<(), String> {
        let hour = hour.unwrap_or_else(|| self.time.hour());
        let minute = minute.unwrap_or_else(|| self.time.minute());
        let second = second.unwrap_or_else(|| self.time.second());
        self.time = NaiveTime::from_hms_opt(hour, minute, second)
            .ok_or_else(|| "invalid SHEF observation time".to_string())?;
        Ok(())
    }

    /// Applies an hour/minute/second clock and handles the SHEF `24:00` form.
    fn set_clock(&mut self, hour: u32, minute: u32, second: u32) -> Result<(), String> {
        if hour == 24 {
            if minute != 0 || second != 0 {
                return Err("invalid SHEF observation time".to_string());
            }
            self.time = NaiveTime::from_hms_opt(0, 0, 0).expect("valid midnight");
            if let Some(date) = self.date {
                self.date = Some(
                    date.checked_add_signed(Duration::days(1))
                        .ok_or_else(|| "SHEF observation date overflow".to_string())?,
                );
            }
            return Ok(());
        }
        self.time = NaiveTime::from_hms_opt(hour, minute, second)
            .ok_or_else(|| "invalid SHEF observation time".to_string())?;
        Ok(())
    }
}

/// Parses an `.E` interval element `DI<unit><sign><digits>`.
fn parse_interval(token: &str) -> Result<ShefInterval, String> {
    let rest = token
        .strip_prefix("DI")
        .ok_or_else(|| format!("invalid SHEF interval element `{token}`"))?;
    let mut chars = rest.chars();
    let unit = chars
        .next()
        .ok_or_else(|| format!("invalid SHEF interval element `{token}`"))?;
    if !matches!(unit, 'S' | 'N' | 'H' | 'D') {
        return Err(format!("unsupported SHEF interval unit `{unit}`"));
    }
    let amount_text = chars.as_str();
    if amount_text.is_empty() {
        return Err(format!("invalid SHEF interval element `{token}`"));
    }
    let amount = amount_text
        .parse::<i64>()
        .map_err(|_| format!("invalid SHEF interval element `{token}`"))?;
    if amount == 0 {
        return Err(format!("invalid SHEF interval element `{token}`"));
    }
    Ok(ShefInterval { unit, amount })
}

/// Copies a base state and applies a series offset for one `.E` value.
fn state_with_offset(base: &TimeState, interval: ShefInterval, index: usize) -> TimeState {
    let mut next = base.clone();
    let Some(date) = base.date else {
        return next;
    };
    let Some(delta) = interval.delta(index) else {
        return next;
    };
    let Some(shifted) = NaiveDateTime::new(date, base.time).checked_add_signed(delta) else {
        return next;
    };
    next.date = Some(shifted.date());
    next.time = shifted.time();
    next
}

/// Parses a SHEF data value with missing, trace, qualifier, and scaling rules.
fn parse_shef_value<'a>(
    token: &'a str,
    parameter: &str,
    state_qualifier: Option<&str>,
) -> Result<(ShefValue, &'a str, Option<String>), String> {
    let raw_value = token.trim();
    let upper = raw_value.to_ascii_uppercase();
    if matches!(upper.as_str(), "M" | "MM" | "+" | "-" | "-9999") {
        return Ok((
            ShefValue::Missing,
            raw_value,
            state_qualifier.map(str::to_string),
        ));
    }
    let physical_element = parameter.get(..2).unwrap_or(parameter);
    if upper == "T" {
        if matches!(physical_element, "PP" | "PC" | "PY" | "SD" | "SF" | "SW") {
            return Ok((
                ShefValue::Trace,
                raw_value,
                state_qualifier.map(str::to_string),
            ));
        }
        return Err("trace is only valid for precipitation and snow elements".to_string());
    }
    let (number_text, value_qualifier) = if upper.parse::<f64>().is_ok() {
        (upper.as_str(), None)
    } else if upper.len() >= 2 {
        let (prefix, last) = upper.split_at(upper.len() - 1);
        if last.len() == 1
            && last.as_bytes()[0].is_ascii_uppercase()
            && prefix.parse::<f64>().is_ok()
        {
            (prefix, last.chars().next())
        } else {
            return Err(format!("unsupported value token `{raw_value}`"));
        }
    } else {
        return Err(format!("unsupported value token `{raw_value}`"));
    };
    let mut value = number_text
        .parse::<f64>()
        .map_err(|_| format!("unsupported value token `{raw_value}`"))?;
    if !value.is_finite() {
        return Err("SHEF value is not finite".to_string());
    }
    if matches!(physical_element, "PP" | "PC" | "PY")
        && !number_text.contains('.')
        && !number_text.contains('e')
        && !number_text.contains('E')
    {
        value /= 100.0;
    }
    let qualifier = value_qualifier
        .map(|qualifier| qualifier.to_string())
        .or_else(|| state_qualifier.map(str::to_string));
    Ok((ShefValue::Measured { value }, raw_value, qualifier))
}

/// Returns default English or SI units for common map physical elements.
fn default_units(physical_element: &str, units_code: Option<&str>) -> Option<&'static str> {
    let si = units_code.is_some_and(|code| code.eq_ignore_ascii_case("S"));
    match physical_element {
        "PP" | "PC" | "PY" => Some(if si { "mm" } else { "in" }),
        "HG" | "HF" | "HP" | "HN" | "HD" => Some(if si { "m" } else { "ft" }),
        "QR" | "QI" | "QD" | "QF" | "QS" => Some(if si { "m3/s" } else { "cfs" }),
        "TA" | "TX" | "TN" | "TW" | "TD" | "SE" => Some(if si { "C" } else { "F" }),
        "SD" | "SF" => Some(if si { "cm" } else { "in" }),
        "SW" | "SB" | "SM" | "SP" | "SU" => Some(if si { "mm" } else { "in" }),
        _ => None,
    }
}

/// Strips the two-character statement prefix when its letter matches.
fn strip_statement_prefix(line: &str, kind: u8) -> Option<&str> {
    let bytes = line.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'.' && bytes[1].eq_ignore_ascii_case(&kind) {
        line.get(2..)
    } else {
        None
    }
}

/// Splits the first whitespace-delimited token and returns the remaining text.
fn split_token(text: &str) -> (&str, &str) {
    let trimmed = text.trim_start();
    let Some(end) = trimmed.find(char::is_whitespace) else {
        return (trimmed, "");
    };
    (
        trimmed.get(..end).unwrap_or(""),
        trimmed.get(end..).unwrap_or("").trim_start(),
    )
}

/// Extracts an optional time zone token when the next field is not a data element.
fn extract_optional_zone(rest: &str) -> (Option<String>, &str) {
    let (token, remaining) = split_token(rest);
    if is_time_zone_token(token) {
        return (Some(token.to_ascii_uppercase()), remaining);
    }
    (None, rest.trim_start())
}

/// Recognizes SHEF time zone designators without confusing parameter codes.
fn is_time_zone_token(token: &str) -> bool {
    let upper = token.to_ascii_uppercase();
    if upper.len() == 1 && upper.as_bytes()[0].is_ascii_alphabetic() {
        return true;
    }
    matches!(
        upper.as_str(),
        "AD" | "AS"
            | "ED"
            | "ES"
            | "CD"
            | "CS"
            | "MD"
            | "MS"
            | "PD"
            | "PS"
            | "YD"
            | "YS"
            | "HS"
            | "LD"
            | "LS"
            | "BD"
            | "BS"
            | "UTC"
            | "GMT"
    )
}

/// Checks whether an element starts with a SHEF date or control designator.
fn is_control_element(element: &str) -> bool {
    let bytes = element.as_bytes();
    bytes.len() >= 2
        && bytes[0] == b'D'
        && bytes[1].is_ascii_alphabetic()
        && !element.contains(char::is_whitespace)
}

/// Validates a SHEF location or message source identifier.
fn is_valid_locid(token: &str) -> bool {
    (3..=8).contains(&token.len())
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

/// Validates a two-to-seven-character parameter code.
fn is_parameter_code(token: &str) -> bool {
    (2..=7).contains(&token.len())
        && token.as_bytes()[0].is_ascii_alphabetic()
        && token.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && !token.starts_with('D')
}

/// Resolves a SHEF date token into a calendar date.
fn parse_date_token(token: &str, reference_time: DateTime<Utc>) -> Option<NaiveDate> {
    if !token.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match token.len() {
        4 => {
            let month = token.get(..2)?.parse::<u32>().ok()?;
            let day = token.get(2..)?.parse::<u32>().ok()?;
            nearest_date(month, day, reference_time)
        }
        6 => parse_yymmdd(token, reference_time),
        8 => parse_ccyymmdd(token),
        _ => None,
    }
}

/// Resolves `mmdd` in the year nearest the reference date.
fn nearest_date(month: u32, day: u32, reference_time: DateTime<Utc>) -> Option<NaiveDate> {
    let reference_date = reference_time.date_naive();
    let year = reference_date.year();
    let mut best: Option<(i64, NaiveDate)> = None;
    for candidate_year in (year - 1)..=(year + 1) {
        if let Some(candidate) = NaiveDate::from_ymd_opt(candidate_year, month, day) {
            let distance = (candidate - reference_date).num_days().abs();
            if best.is_none_or(|(best_distance, _)| distance < best_distance) {
                best = Some((distance, candidate));
            }
        }
    }
    best.map(|(_, date)| date)
}

/// Resolves `yymmdd` in the century nearest the reference year.
fn parse_yymmdd(token: &str, reference_time: DateTime<Utc>) -> Option<NaiveDate> {
    let year_suffix = token.get(..2)?.parse::<u32>().ok()?;
    let month = token.get(2..4)?.parse::<u32>().ok()?;
    let day = token.get(4..6)?.parse::<u32>().ok()?;
    resolve_two_digit_year_date(year_suffix, month, day, reference_time)
}

/// Resolves a two-digit year and date in the century nearest the reference year.
fn resolve_two_digit_year_date(
    year_suffix: u32,
    month: u32,
    day: u32,
    reference_time: DateTime<Utc>,
) -> Option<NaiveDate> {
    // Reference year anchors century selection.
    let reference_year = reference_time.year();
    // Best candidate tracks the closest valid year and its date.
    let mut best: Option<(i32, NaiveDate)> = None;
    for century in [1900, 2000, 2100] {
        // Candidate year combines the century with the two-digit year.
        let year = century + i32::try_from(year_suffix).ok()?;
        // Only valid calendar dates become century candidates.
        if let Some(candidate) = NaiveDate::from_ymd_opt(year, month, day) {
            // Distance measures the gap from the reference year.
            let distance = (year - reference_year).abs();
            if best.is_none_or(|(best_distance, _)| distance < best_distance) {
                best = Some((distance, candidate));
            }
        }
    }
    best.map(|(_, date)| date)
}

/// Resolves `ccyymmdd` within the SHEF century bounds.
fn parse_ccyymmdd(token: &str) -> Option<NaiveDate> {
    let year = token.get(..4)?.parse::<i32>().ok()?;
    if !(1700..=2199).contains(&year) {
        return None;
    }
    let month = token.get(4..6)?.parse::<u32>().ok()?;
    let day = token.get(6..8)?.parse::<u32>().ok()?;
    NaiveDate::from_ymd_opt(year, month, day)
}

/// Builds a date for an explicit year while preserving day validity.
fn nearest_date_for_year(
    year: i32,
    month: u32,
    day: u32,
    _reference_time: DateTime<Utc>,
) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, day)
}

/// Parses a fixed-width unsigned component from a control element.
fn parse_digits(text: &str, expected_len: usize) -> Result<u32, String> {
    if text.len() != expected_len || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("invalid SHEF numeric field `{text}`"));
    }
    text.parse::<u32>()
        .map_err(|_| format!("invalid SHEF numeric field `{text}`"))
}

/// Parses `hh`, `hhmm`, or `hhmmss` clock digits.
fn parse_clock(rest: &str) -> Result<(u32, u32, u32), String> {
    match rest.len() {
        2 => Ok((parse_digits(rest, 2)?, 0, 0)),
        4 => Ok((
            parse_digits(rest.get(..2).unwrap_or(""), 2)?,
            parse_digits(rest.get(2..).unwrap_or(""), 2)?,
            0,
        )),
        6 => Ok((
            parse_digits(rest.get(..2).unwrap_or(""), 2)?,
            parse_digits(rest.get(2..4).unwrap_or(""), 2)?,
            parse_digits(rest.get(4..).unwrap_or(""), 2)?,
        )),
        _ => Err(format!("invalid SHEF hour element `DH{rest}`")),
    }
}

/// Builds one stable SHEF parse issue with source line context.
fn shef_issue(code: &'static str, message: impl Into<String>, line: &str) -> ProductParseIssue {
    ProductParseIssue::new("shef_parse", code, message, Some(line.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};

    use super::{ShefFormat, ShefValue, parse_shef_bulletin};

    fn reference_time() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 20, 5, 0, 0)
            .single()
            .expect("valid reference time")
    }

    #[test]
    fn parses_rr7_hourly_precipitation_a_format() {
        let text = ".A 1V4 1220 DH0500/PPH 0.00\n";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        assert_eq!(bulletin.observations.len(), 1);
        let observation = &bulletin.observations[0];
        assert_eq!(observation.station, "1V4");
        assert_eq!(observation.format, ShefFormat::A);
        assert_eq!(observation.parameter, "PPH");
        assert_eq!(observation.physical_element, "PP");
        assert_eq!(
            observation.observed_at.as_deref(),
            Some("2026-12-20T05:00:00+00:00")
        );
        assert_eq!(observation.value, ShefValue::Measured { value: 0.0 });
        assert_eq!(observation.units.as_deref(), Some("in"));
    }

    #[test]
    fn parses_rr6_fifteen_minute_criteria_e_format() {
        let text = ".E TOP 1020 DH1200/PPC/DIN15/0.00/0.25/M/0.75: C = 0.50/.25\n";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        assert_eq!(bulletin.observations.len(), 4);
        assert_eq!(bulletin.observations[0].format, ShefFormat::E);
        assert_eq!(
            bulletin.observations[0].observed_at.as_deref(),
            Some("2026-10-20T12:00:00+00:00")
        );
        assert_eq!(
            bulletin.observations[1].observed_at.as_deref(),
            Some("2026-10-20T12:15:00+00:00")
        );
        assert_eq!(bulletin.observations[2].value, ShefValue::Missing);
        assert_eq!(
            bulletin.observations[2].observed_at.as_deref(),
            Some("2026-10-20T12:30:00+00:00")
        );
        assert_eq!(
            bulletin.observations[3].value,
            ShefValue::Measured { value: 0.75 }
        );
        assert_eq!(
            bulletin.observations[3].observed_at.as_deref(),
            Some("2026-10-20T12:45:00+00:00")
        );
    }

    #[test]
    fn parses_rrs_multiple_a_statements() {
        let text = "\
:&&HADS SOR REPORT FOR USER TWC
.A BCSA3 20261203 DH0000/PPHRG 0.00
.A BNGA3 20261203 DH0000/PPHRG 0.00
.A HUAA3 20261203 DH0000/PPHRG 0.00
:END OF REPORT
";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        assert_eq!(bulletin.observations.len(), 3);
        assert_eq!(bulletin.observations[0].station, "BCSA3");
        assert_eq!(
            bulletin.observations[0].observed_at.as_deref(),
            Some("2026-12-03T00:00:00+00:00")
        );
    }

    #[test]
    fn parses_b_format_roundup_with_missing_and_trace() {
        let text = "\
.B TOP 1010 C DH08/HG/PP : FIRST DATA ROUNDUP FROM TOPEKA
MRYK1 2.75/.50 :MARYSVILLE, KS
NLSK1 10.3/.55 :NILES, KS
LVNK1 5.7/+ :LEAVENWORTH, KS
MTTK1 +/2.75 :MANHATTAN, KS
.END
";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert_eq!(bulletin.observations.len(), 8);
        let lvn = bulletin
            .observations
            .iter()
            .find(|observation| observation.station == "LVNK1" && observation.parameter == "PP")
            .expect("LVNK1 precip");
        assert_eq!(lvn.value, ShefValue::Missing);
        let mtt = bulletin
            .observations
            .iter()
            .find(|observation| observation.station == "MTTK1" && observation.parameter == "HG")
            .expect("MTTK1 stage");
        assert_eq!(mtt.value, ShefValue::Missing);
        assert_eq!(lvn.observed_at, None);
        assert_eq!(lvn.time_zone.as_deref(), Some("C"));
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "unsupported_shef_time_zone")
        );
    }

    #[test]
    fn parses_b_format_with_override_units_and_packed_rows() {
        let text = "\
.B LUB 0301 C DH08/PP
BIST2 0.25, BNFT2 0.08
.END
";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert_eq!(bulletin.observations.len(), 2);
        assert_eq!(bulletin.observations[1].station, "BNFT2");
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "unsupported_shef_time_zone")
        );
    }

    #[test]
    fn parses_trace_and_si_units() {
        let text = ".A TEST1 0102 Z DH08/DUS/PP T/DUE/TA 5.0: comment\n";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        let trace = bulletin
            .observations
            .iter()
            .find(|observation| observation.parameter == "PP")
            .expect("PP");
        assert_eq!(trace.value, ShefValue::Trace);
        assert_eq!(trace.units.as_deref(), Some("mm"));
        let temperature = bulletin
            .observations
            .iter()
            .find(|observation| observation.parameter == "TA")
            .expect("TA");
        assert_eq!(temperature.units.as_deref(), Some("F"));
        assert_eq!(temperature.units_code.as_deref(), Some("E"));
    }

    #[test]
    fn preserves_unknown_timestamp_for_local_time_zone() {
        let text = ".A EGTM7 1120 C DH08/HG 5.75/QR 5.97/PP 2.15\n";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert_eq!(bulletin.observations.len(), 3);
        assert!(
            bulletin
                .observations
                .iter()
                .all(|observation| observation.observed_at.is_none())
        );
        assert_eq!(bulletin.observations[0].time_zone.as_deref(), Some("C"));
        assert_eq!(bulletin.observations[0].station, "EGTM7");
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "unsupported_shef_time_zone")
        );
    }

    #[test]
    fn rejects_unsupported_format_and_keeps_valid_statement() {
        let text = ".AR TEST1 0102 Z DH08/HG 5.0\n.A TEST1 0102 Z DH08/HG 6.0\n.G BAD\n";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert_eq!(bulletin.observations.len(), 1);
        assert_eq!(
            bulletin.observations[0].value,
            ShefValue::Measured { value: 6.0 }
        );
        assert_eq!(
            issues
                .iter()
                .filter(|issue| issue.code == "unsupported_shef_encoding")
                .count(),
            2
        );
    }

    #[test]
    fn rejects_b_without_end_and_invalid_value() {
        let text = "\
.B TOP 1010 Z DH08/HG
MRYK1 2.75
BAD ********
";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert_eq!(bulletin.observations.len(), 1);
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "invalid_shef_body_row")
        );
        assert!(
            issues
                .iter()
                .any(|issue| issue.code == "missing_shef_terminator")
        );
    }

    #[test]
    fn recognizes_ad_zone_without_parsing_it_as_data() {
        let text = "\
.A TEST1 0115 AD DH08/HG 5.5
.B TOP 0115 AD DH08/HG
STN1 6.5
.END
";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert_eq!(bulletin.observations.len(), 2);
        for observation in &bulletin.observations {
            assert_eq!(observation.time_zone.as_deref(), Some("AD"));
            assert!(observation.observed_at.is_none());
            assert_eq!(observation.raw_time, "0115 AD DH08");
        }
        assert_eq!(bulletin.observations[0].parameter, "HG");
        assert_eq!(
            bulletin.observations[0].value,
            ShefValue::Measured { value: 5.5 }
        );
        assert_eq!(bulletin.observations[1].station, "STN1");
        assert_eq!(bulletin.observations[1].parameter, "HG");
        assert_eq!(
            bulletin.observations[1].value,
            ShefValue::Measured { value: 6.5 }
        );
        assert_eq!(
            issues
                .iter()
                .filter(|issue| issue.code == "unsupported_shef_time_zone")
                .count(),
            2
        );
        assert!(
            issues
                .iter()
                .all(|issue| issue.code == "unsupported_shef_time_zone"),
            "unexpected issues: {issues:?}"
        );
    }

    #[test]
    fn uses_documented_snow_element_units() {
        let english = ".A TEST1 1220 Z DH08/SE 32/SD 5/SF 2/SW 1\n";
        let (bulletin, issues) = parse_shef_bulletin(english, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        let units: Vec<_> = bulletin
            .observations
            .iter()
            .map(|observation| (observation.parameter.as_str(), observation.units.as_deref()))
            .collect();
        assert_eq!(
            units,
            [
                ("SE", Some("F")),
                ("SD", Some("in")),
                ("SF", Some("in")),
                ("SW", Some("in")),
            ]
        );

        let metric = ".A TEST1 1220 Z DUS/DH08/SE 0/SD 5/SF 2/SW 1\n";
        let (bulletin, issues) = parse_shef_bulletin(metric, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        let units: Vec<_> = bulletin
            .observations
            .iter()
            .map(|observation| (observation.parameter.as_str(), observation.units.as_deref()))
            .collect();
        assert_eq!(
            units,
            [
                ("SE", Some("C")),
                ("SD", Some("cm")),
                ("SF", Some("cm")),
                ("SW", Some("mm")),
            ]
        );
    }

    #[test]
    fn accepts_trace_for_documented_snow_elements_only() {
        let text = ".A TEST1 1220 Z DH08/SD T/SF T/SW T/SE T\n";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert_eq!(bulletin.observations.len(), 3);
        assert_eq!(
            bulletin
                .observations
                .iter()
                .map(|observation| (observation.parameter.as_str(), observation.value.clone()))
                .collect::<Vec<_>>(),
            [
                ("SD", ShefValue::Trace),
                ("SF", ShefValue::Trace),
                ("SW", ShefValue::Trace),
            ]
        );
        assert_eq!(issues.len(), 1, "unexpected issues: {issues:?}");
        assert_eq!(issues[0].code, "invalid_shef_value");
    }

    #[test]
    fn parses_documented_dy_year_controls() {
        let text = "\
.A DYA1 1220 Z DY27/HG 1
.A DYA2 1220 Z DH06/DY2601/HG 2
.A DYA3 1220 Z DH06/DY260102/HG 3
.A DYA4 1220 Z DH0630/DY26010212/HG 4
.A DYA5 1220 Z DH06/DY2601021230/HG 5
";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        let times: Vec<_> = bulletin
            .observations
            .iter()
            .map(|observation| observation.observed_at.as_deref())
            .collect();
        assert_eq!(
            times,
            [
                Some("2027-12-20T12:00:00+00:00"),
                Some("2026-01-20T06:00:00+00:00"),
                Some("2026-01-02T06:00:00+00:00"),
                Some("2026-01-02T12:00:00+00:00"),
                Some("2026-01-02T12:30:00+00:00"),
            ]
        );
    }

    #[test]
    fn parses_documented_dt_century_controls() {
        let text = "\
.A DTA1 1220 Z DT19/HG 1
.A DTA2 1220 Z DH06/DT2027/HG 2
.A DTA3 1220 Z DH06/DT20260102/HG 3
.A DTA4 1220 Z DH0630/DT2026010212/HG 4
.A DTA5 1220 Z DH06/DT202601021230/HG 5
";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        let times: Vec<_> = bulletin
            .observations
            .iter()
            .map(|observation| observation.observed_at.as_deref())
            .collect();
        assert_eq!(
            times,
            [
                Some("1926-12-20T12:00:00+00:00"),
                Some("2027-12-20T06:00:00+00:00"),
                Some("2026-01-02T06:00:00+00:00"),
                Some("2026-01-02T12:00:00+00:00"),
                Some("2026-01-02T12:30:00+00:00"),
            ]
        );
    }

    #[test]
    fn consumes_multiple_b_station_date_overrides_before_values() {
        let text = "\
.B TOP 1010 Z DH08/HG/PP
STN1 DH08/DM1220/2.75/0.50
.END
";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let bulletin = bulletin.expect("SHEF bulletin");
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
        assert_eq!(bulletin.observations.len(), 2);
        for observation in &bulletin.observations {
            assert_eq!(observation.station, "STN1");
            assert_eq!(
                observation.observed_at.as_deref(),
                Some("2026-12-20T08:00:00+00:00")
            );
        }
        assert_eq!(bulletin.observations[0].parameter, "HG");
        assert_eq!(
            bulletin.observations[0].value,
            ShefValue::Measured { value: 2.75 }
        );
        assert_eq!(bulletin.observations[1].parameter, "PP");
        assert_eq!(
            bulletin.observations[1].value,
            ShefValue::Measured { value: 0.5 }
        );
    }
}
