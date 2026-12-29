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
    /// Revision of a single-station statement, encoded as `.AR`.
    Ar,
    /// Multiple-station header-driven `.B` block.
    B,
    /// Single-station evenly spaced `.E` series.
    E,
    /// Revision of an evenly spaced series, encoded as `.ER`.
    Er,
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
    /// Creation control as transmitted, separate from the observation clock.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub creation_control: Option<String>,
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
    /// None denotes 2400 at the end of the stated day.
    time: Option<NaiveTime>,
    /// Seconds, minutes and hours from the explicit series anchor.
    series_elapsed: Duration,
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
    /// A relative control shifts observations, not the explicit clock for the next control.
    relative: Option<(ShefInterval, String)>,
    // Creation time does not shift a station's observation series.
    creation_control: Option<String>,
}

impl TimeState {
    /// Validate the common date, zone and creation controls once per statement.
    fn from_header(
        date_token: &str,
        zone: Option<String>,
        data: &str,
        reference_time: DateTime<Utc>,
        raw_line: &str,
        issues: &mut Vec<ProductParseIssue>,
    ) -> Self {
        // MMDD may need adjustment from a later DC creation control.
        let date = parse_date_token(date_token, reference_time);
        if date.is_none() {
            issues.push(shef_issue(
                "invalid_shef_date",
                format!("could not parse SHEF date `{date_token}`"),
                raw_line,
            ));
        }
        // A missing zone means UTC; a missing local hour means end of day.
        let minutes = zone_minutes(zone.as_deref().unwrap_or("Z"));
        if minutes.is_none() {
            issues.push(shef_issue(
                "unsupported_shef_time_zone",
                format!(
                    "SHEF time zone `{}` is not converted to UTC",
                    zone.as_deref().unwrap_or_default()
                ),
                raw_line,
            ));
        }
        // Keep the printed tokens even if an absolute time is unavailable.
        let mut state = Self {
            date,
            time: if minutes == Some(0) {
                NaiveTime::from_hms_opt(12, 0, 0)
            } else {
                None
            },
            zone,
            series_elapsed: Duration::zero(),
            units_code: None,
            qualifier: None,
            raw_date: date_token.to_ascii_uppercase(),
            time_text: String::new(),
            relative: None,
            creation_control: None,
        };
        resolve_creation(&mut state, data, reference_time, raw_line, issues);
        state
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
        if let Some((_, token)) = &self.relative {
            parts.push(token.clone());
        }
        parts.join(" ")
    }

    /// Translate the local date and clock under SHEF §§4.4.1 and 5.2.6.
    fn observed_at(&self) -> Option<String> {
        // Midnight at the end of the stated date is distinct from 0000.
        let mut local = self.local_time()?;
        // Subdaily intervals count elapsed time even during a clock change.
        let mut elapsed = self.series_elapsed;
        if let Some((interval, _)) = &self.relative {
            // A daily offset preserves the wall clock rather than the elapsed hours.
            let delta = interval.delta(1)?;
            if interval.unit == 'D' {
                local = local.checked_add_signed(delta)?;
            } else {
                elapsed = elapsed.checked_add(&delta)?;
            }
        }
        // Only single-letter regional designators observe seasonal changes.
        let zone = self.zone.as_deref().unwrap_or("Z");
        // Table 8 gives the adjustment to add when translating a local time to UTC.
        let mut minutes = zone_minutes(zone)?;
        if zone.len() == 1 && !matches!(zone, "Z" | "J" | "H") && daylight_time(local)? {
            minutes -= 60;
        }
        Some(
            local
                .checked_add_signed(Duration::minutes(minutes))?
                .checked_add_signed(elapsed)?
                .and_utc()
                .to_rfc3339(),
        )
    }

    /// Defer the 2400 rollover so an explicit clock can replace the default.
    fn local_time(&self) -> Option<NaiveDateTime> {
        match self.time {
            Some(time) => Some(self.date?.and_time(time)),
            None => self.date?.succ_opt()?.and_hms_opt(0, 0, 0),
        }
    }
}

/// Return minutes to UTC for Table 8 designators, before seasonal adjustments.
fn zone_minutes(zone: &str) -> Option<i64> {
    Some(match zone {
        "Z" | "UTC" | "GMT" => 0,
        "J" => -480,
        "N" => 210,
        "NS" => 150,
        "AD" => 180,
        "A" | "AS" | "ED" => 240,
        "E" | "ES" | "CD" => 300,
        "C" | "CS" | "MD" => 360,
        "M" | "MS" | "PD" | "YD" => 420,
        "P" | "PS" | "Y" | "YS" | "LD" => 480,
        "L" | "LS" | "BD" => 540,
        "B" | "BS" | "H" | "HS" => 600,
        _ => return None,
    })
}

/// Apply SHEF's transition-hour convention rather than the host time zone.
fn daylight_time(local: NaiveDateTime) -> Option<bool> {
    // The historical Sunday rules changed in 1987 and 2007 (SHEF §5.2.3).
    let year = local.year();
    // Use the first Sunday of the next month to find a final Sunday.
    let sunday =
        |month, nth| NaiveDate::from_weekday_of_month_opt(year, month, chrono::Weekday::Sun, nth);
    // Earlier years include exceptional start dates outside these rules.
    let (start, end) = match year {
        ..1976 => return None,
        1976..1987 => (
            sunday(5, 1)? - Duration::weeks(1),
            sunday(11, 1)? - Duration::weeks(1),
        ),
        1987..2007 => (sunday(4, 1)?, sunday(11, 1)? - Duration::weeks(1)),
        _ => (sunday(3, 2)?, sunday(11, 1)?),
    };
    // 0200 uses the outgoing offset. Spring clocks resume after 0300.
    if local > start.and_hms_opt(2, 0, 0)? && local <= start.and_hms_opt(3, 0, 0)? {
        return None;
    }
    Some(local > start.and_hms_opt(3, 0, 0)? && local <= end.and_hms_opt(2, 0, 0)?)
}

/// A relative date control or series interval in the units sent by the observer.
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
        Duration::try_seconds(seconds)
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
            FormatParse::Supported(format @ (ShefFormat::A | ShefFormat::Ar)) => {
                index += 1;
                // Only the final station on a joined line can own a continuation.
                let mut statement = trimmed;
                // A decimal point in a value is not a statement designator.
                let mut kind = format;
                while let Some((head, tail, next_kind)) = next_station(statement) {
                    parse_a_statement(
                        head,
                        kind,
                        &[],
                        &mut index,
                        reference_time,
                        &mut observations,
                        &mut issues,
                    );
                    statement = tail;
                    kind = next_kind;
                }
                parse_a_statement(
                    statement,
                    kind,
                    &lines,
                    &mut index,
                    reference_time,
                    &mut observations,
                    &mut issues,
                );
            }
            FormatParse::Supported(format @ (ShefFormat::E | ShefFormat::Er)) => {
                index += 1;
                parse_e_statement(
                    trimmed,
                    format,
                    &lines,
                    &mut index,
                    reference_time,
                    &mut observations,
                    &mut issues,
                );
            }
            FormatParse::Supported(ShefFormat::B) => {
                let header_line = trimmed;
                // The header captures the clock separately for each parameter.
                let parameters = parse_b_header(header_line, reference_time, &mut issues);
                index += 1;
                let mut terminated = false;
                // Read a service note once, only when a rainfall row refers to it.
                let mut outage = None;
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
                    // A confirmed outage supplies neither a zero nor an explicit missing reading.
                    if let Some(airport) = airport_placeholder(body_trimmed)
                        && parameters.iter().all(|p| p.code.starts_with("PP"))
                        && outage
                            .get_or_insert_with(|| rainfall_outages(&lines[index + 1..]))
                            .iter()
                            .any(|name| name == &airport)
                    {
                        index += 1;
                        continue;
                    }
                    // Paired comments can contain station names and commas between fields.
                    let code_part = body_trimmed
                        .split(':')
                        .step_by(2)
                        .collect::<Vec<_>>()
                        .join(" ");
                    parse_b_body_line(
                        &code_part,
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
    if upper.split_whitespace().next() == Some("AR") {
        return FormatParse::Supported(ShefFormat::Ar);
    }
    if upper.split_whitespace().next() == Some("ER") {
        return FormatParse::Supported(ShefFormat::Er);
    }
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

/// Locate a new single-station designator before the comment portion of a joined line.
fn next_station(line: &str) -> Option<(&str, &str, ShefFormat)> {
    // A statement after a comment marker is prose, not data.
    let data = line.split(':').next()?;
    for (index, _) in data.match_indices('.').skip(1) {
        // Avoid scanning the rest of the line for every decimal point.
        let token = split_token(&data[index..]).0;
        if token.eq_ignore_ascii_case(".A") || token.eq_ignore_ascii_case(".AR") {
            // Keep the revised status of the new station separate from its predecessor.
            let kind = if token.len() == 2 {
                ShefFormat::A
            } else {
                ShefFormat::Ar
            };
            return Some((&line[..index], &line[index..], kind));
        }
    }
    None
}

/// Parses original and revised single-station observations.
fn parse_a_statement(
    line: &str,
    format: ShefFormat,
    lines: &[&str],
    index: &mut usize,
    reference_time: DateTime<Utc>,
    observations: &mut Vec<ShefObservation>,
    issues: &mut Vec<ProductParseIssue>,
) {
    let raw_line = line.trim();
    let code_part = raw_line.split(':').next().unwrap_or("").trim();
    // The classifier has validated the complete .A or .AR designator.
    let (_, rest) = split_token(code_part);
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
    // The zone precedes controls in every supported format.
    let (zone, data_string) = extract_optional_zone(rest.trim_start());
    // Each statement starts with its own observation clock.
    let mut state = TimeState::from_header(
        date_token,
        zone,
        data_string,
        reference_time,
        raw_line,
        issues,
    );
    if data_string.trim().is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.A` statement is missing the data string",
            raw_line,
        ));
        return;
    }
    // Continuations share the previous date, station, controls and qualifiers.
    let mut source = raw_line;
    // Maintain the physical line for every observation and error.
    let mut data = data_string;
    // Nonconsecutive designators are diagnosed by the outer parser.
    let mut next = 1usize;
    loop {
        for element in data.split('/') {
            // Use the actual continuation as source evidence.
            let raw_line = source;
            // Slashes delimit elements regardless of whitespace padding.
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
            // A data element contains one parameter code and a value.
            let mut parts = element.split_whitespace();
            // Skip empty elements between consecutive separators.
            let Some(parameter_token) = parts.next() else {
                continue;
            };
            // Normalize the code without rewriting the reported value.
            let parameter = parameter_token.to_ascii_uppercase();
            // Missing observations require an explicit SHEF marker.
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
                        &station, format, &state, &parameter, value, raw_value, qualifier,
                        raw_line, issues,
                    ));
                }
                Err(message) => issues.push(shef_issue(
                    "invalid_shef_value",
                    format!("SHEF parameter `{parameter}` has an invalid value: {message}"),
                    raw_line,
                )),
            }
        }
        let Some(line) = lines.get(*index) else {
            break;
        };
        // Split the control prefix from the continued observations.
        let (tag, tail) = split_token(line.trim());
        if !tag.eq_ignore_ascii_case(&format!(".A{next}")) {
            break;
        }
        source = line.trim();
        data = tail.split(':').next().unwrap_or_default().trim();
        if data.is_empty() {
            break;
        }
        next += 1;
        *index += 1;
    }
}

/// Parses an `.E` statement into evenly spaced observations.
fn parse_e_statement(
    line: &str,
    format: ShefFormat,
    lines: &[&str],
    index: &mut usize,
    reference_time: DateTime<Utc>,
    observations: &mut Vec<ShefObservation>,
    issues: &mut Vec<ProductParseIssue>,
) {
    let raw_line = line.trim();
    let code_part = raw_line.split(':').next().unwrap_or("").trim();
    // Consume the complete validated designator, including the revision suffix.
    let (_, rest) = split_token(code_part);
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
    // The zone precedes controls in every supported format.
    let (zone, data_string) = extract_optional_zone(rest.trim_start());
    // Each statement starts with its own observation clock.
    let mut state = TimeState::from_header(
        date_token,
        zone,
        data_string,
        reference_time,
        raw_line,
        issues,
    );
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
    // Count slots, not successful decodes, so a corrupt value never shifts its neighbors.
    let mut value_count = 0usize;
    // Process each physical line separately to preserve comments and source evidence.
    let mut source = raw_line;
    // The first line includes controls; continuations supply more values.
    let mut data = data_string;
    // Both cyclic single digits and increasing numbers occur on RRMMFL.
    let mut next_line = 1usize;
    loop {
        for element in data.split('/') {
            let element = element.trim();
            if element.is_empty() {
                continue;
            }
            if value_count == 0 && is_control_element(element) {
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
            for token in element.split_whitespace() {
                // Invalid offsets must not silently reuse the starting time.
                let slot = value_count;
                value_count += 1;
                let Some(value_state) = state_with_offset(&state, interval_spec, slot) else {
                    issues.push(shef_issue(
                        "invalid_shef_time_element",
                        "SHEF series time is out of range",
                        source,
                    ));
                    return;
                };
                match parse_shef_value(token, parameter_code, value_state.qualifier.as_deref()) {
                    Ok((value, raw_value, qualifier)) => {
                        observations.push(build_observation(
                            &station,
                            format,
                            &value_state,
                            parameter_code,
                            value,
                            raw_value,
                            qualifier,
                            source,
                            issues,
                        ));
                    }
                    Err(message) => issues.push(shef_issue(
                        "invalid_shef_value",
                        format!(
                            "SHEF parameter `{parameter_code}` has an invalid value: {message}"
                        ),
                        source,
                    )),
                }
            }
        }
        if parameter.is_none() || interval.is_none() {
            break;
        }
        let Some(next) = lines.get(*index).map(|l| l.trim()) else {
            break;
        };
        // Stop at gaps, malformed designators and unrelated statements. The outer parser diagnoses orphans.
        let (designator, payload) = split_token(next);
        // Accept either case without modifying the raw line.
        let Some(number) = designator
            .strip_prefix(".E")
            .or_else(|| designator.strip_prefix(".e"))
        else {
            break;
        };
        // Some revised river forecasts repeat .E1 on every physical continuation.
        if !(format == ShefFormat::Er && number == "1")
            && number != next_line.to_string()
            && number != (next_line % 10).to_string()
        {
            break;
        }
        *index += 1;
        next_line += 1;
        source = next;
        data = payload.split(':').next().unwrap_or_default().trim();
        if data.trim_matches(['/', ' ', '\t']).is_empty() {
            issues.push(shef_issue(
                "invalid_shef_statement",
                "SHEF continuation has no data values",
                source,
            ));
            return;
        }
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

/// Parse the parameter snapshots in one `.B` header.
fn parse_b_header(
    line: &str,
    reference_time: DateTime<Utc>,
    issues: &mut Vec<ProductParseIssue>,
) -> Vec<ParamSpec> {
    let raw_line = line.trim();
    let code_part = raw_line.split(':').next().unwrap_or("").trim();
    let Some(rest) = strip_statement_prefix(code_part, b'B') else {
        return Vec::new();
    };
    let (source_token, rest) = split_token(rest.trim_start());
    let source = source_token.to_ascii_uppercase();
    if !is_valid_locid(&source) {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.B` header has an invalid message source identifier",
            raw_line,
        ));
        return Vec::new();
    }
    let (date_token, rest) = split_token(rest);
    if date_token.is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.B` header is missing the date field",
            raw_line,
        ));
        return Vec::new();
    }
    // The zone precedes controls in every supported format.
    let (zone, control_string) = extract_optional_zone(rest.trim_start());
    // Each statement starts with its own observation clock.
    let mut state = TimeState::from_header(
        date_token,
        zone,
        control_string,
        reference_time,
        raw_line,
        issues,
    );
    let mut parameters = Vec::new();
    if control_string.trim().is_empty() {
        issues.push(shef_issue(
            "invalid_shef_statement",
            "SHEF `.B` header is missing parameter codes",
            raw_line,
        ));
        return parameters;
    }
    for element in control_string.split('/') {
        // Some Hawaii headers separate the DH designator and its hour with whitespace.
        let element = element.trim();
        // Normalize only the two-part control, not arbitrary parameter strings.
        let joined;
        // Preserve the unmodified source in the bulletin diagnostics.
        let element = if let Some((control, time)) = element.split_once(char::is_whitespace)
            && control.eq_ignore_ascii_case("DH")
            && time.trim().bytes().all(|b| b.is_ascii_digit())
        {
            joined = format!("DH{}", time.trim());
            joined.as_str()
        } else {
            element
        };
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
    parameters
}

/// Recognize only a standalone airport identifier with one complete paired comment.
fn airport_placeholder(row: &str) -> Option<String> {
    // A value, packed group or unpaired comment must still go through normal validation.
    let (station, comment) = row.strip_suffix(':')?.split_once(':')?;
    // Match the three-letter station with the prefixed identifier printed in the note.
    let station = station.trim();
    if station.len() != 3
        || !station.bytes().all(|b| b.is_ascii_uppercase())
        || comment.contains(':')
    {
        return None;
    }
    // Require both the printed site name and the explicit reference to the note.
    let airport = comment
        .trim()
        .strip_suffix("See note at bottom")?
        .trim_end()
        .strip_suffix(" (ASOS)")?;
    airport
        .ends_with(" Airport")
        .then(|| format!("{airport} (P{station})"))
}

/// Confirm the unavailable rainfall sites immediately after this block's own terminator.
fn rainfall_outages(lines: &[&str]) -> Vec<String> {
    // Never borrow an outage declaration from another statement or bulletin.
    let mut rest = lines
        .iter()
        .map(|line| line.trim())
        .filter(|s| !s.is_empty());
    if rest.find(|s| s.starts_with('.') || s.starts_with("$$")) != Some(".END")
        || rest.next() != Some("Service Note")
    {
        return Vec::new();
    }
    // The first sentence can wrap between airports.
    let mut sentence = String::new();
    for line in rest {
        if line.starts_with('.') || line.starts_with("$$") {
            break;
        }
        if !sentence.is_empty() {
            sentence.push(' ');
        }
        sentence.push_str(line);
        if line.contains('.') {
            break;
        }
    }
    // Match whole names and identifiers, not mentions or partial station codes.
    let Some(sites) = sentence
        .strip_prefix("Due to software decoder issues, rainfall totals for ")
        .and_then(|s| s.strip_suffix(" are temporarily unavailable."))
    else {
        return Vec::new();
    };
    sites.split(" and ").map(str::to_owned).collect()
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
        if let Err(message) = parse_b_group(
            group,
            raw_line,
            parameters,
            reference_time,
            observations,
            issues,
        ) {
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
    issues: &mut Vec<ProductParseIssue>,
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
        // Resolve the base year before a DD or DM override changes the date token.
        for control in override_controls
            .iter()
            .filter(|control| control.starts_with("DC"))
        {
            resolve_creation(&mut state, control, reference_time, raw_line, issues);
        }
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
            issues,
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
    issues: &mut Vec<ProductParseIssue>,
) -> ShefObservation {
    // Invalid dates and unknown zones already carry a header diagnostic.
    let observed_at = state.observed_at();
    if observed_at.is_none()
        && state.date.is_some()
        && zone_minutes(state.zone.as_deref().unwrap_or("Z")).is_some()
        && !issues.last().is_some_and(|issue| {
            issue.code == "invalid_shef_time_element"
                && issue.line.as_deref() == Some(raw_line.trim())
        })
    {
        issues.push(shef_issue(
            "invalid_shef_time_element",
            "Cannot resolve observation time in the reported time zone.",
            raw_line,
        ));
    }
    let physical_element = parameter.get(..2).unwrap_or(parameter).to_string();
    let effective_units_code = state.units_code.clone();
    ShefObservation {
        station: station.to_string(),
        format,
        observed_at,
        creation_control: state.creation_control.clone(),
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
    // Discard an earlier shift only after an explicit date or time succeeds.
    let result = match kind {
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
        'M' | 'Y' | 'T' => {
            apply_date_control(token, rest, kind, state, reference_time)?;
            Ok(None)
        }
        'J' => Err(format!("unsupported SHEF Julian date element `{token}`")),
        'C' => {
            state.creation_control = Some(token.to_string());
            Ok(None)
        }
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
    }?;
    if matches!(kind, 'S' | 'N' | 'H' | 'D' | 'M' | 'Y' | 'T') {
        state.relative = None;
    }
    Ok(result)
}

/// Resolve DM, DY and DT controls without changing the previous time on failure.
fn apply_date_control(
    token: &str,
    digits: &str,
    kind: char,
    state: &mut TimeState,
    reference_time: DateTime<Utc>,
) -> Result<(), String> {
    // DY permits a month without a day. DT requires both or neither.
    let allowed = match kind {
        'M' | 'Y' => matches!(digits.len(), 2 | 4 | 6 | 8 | 10),
        _ => matches!(digits.len(), 2 | 4 | 8 | 10 | 12),
    };
    if !allowed || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("invalid SHEF date control `{token}`"));
    }
    // Inherit any omitted calendar components from the current observation.
    let base = state.date.unwrap_or_else(|| reference_time.date_naive());
    // A complete date has four digits in DM, six in DY and eight in DT.
    let width = match kind {
        'M' => 4,
        'Y' => 6,
        _ => 8,
    };
    // Separate the optional clock only after validating ASCII and length.
    let (date, clock) = digits.split_at(width.min(digits.len()));
    // Resolve short dates against the base instead of assuming January 1.
    let resolved = match (kind, date.len()) {
        ('M', 2) => NaiveDate::from_ymd_opt(base.year(), parse_digits(date, 2)?, base.day()),
        ('M', 4) => NaiveDate::from_ymd_opt(
            base.year(),
            parse_digits(&date[..2], 2)?,
            parse_digits(&date[2..], 2)?,
        ),
        ('Y', 6) => parse_yymmdd(date, reference_time),
        ('Y', _) => {
            // The optional month replaces the current month.
            let month = if date.len() == 4 {
                parse_digits(&date[2..], 2)?
            } else {
                base.month()
            };
            resolve_two_digit_year_date(
                parse_digits(&date[..2], 2)?,
                month,
                base.day(),
                reference_time,
            )
        }
        ('T', 8) => parse_ccyymmdd(date),
        _ => {
            // A century alone retains the current two-digit year.
            let value = parse_digits(date, date.len())? as i32;
            // At most four decimal digits are present.
            let year = if date.len() == 2 {
                value * 100 + base.year().rem_euclid(100)
            } else {
                value
            };
            NaiveDate::from_ymd_opt(year, base.month(), base.day())
                .filter(|_| (1700..=2199).contains(&year))
        }
    }
    .ok_or_else(|| format!("invalid SHEF date control `{token}`"))?;
    // Validate the clock and any midnight rollover before committing either field.
    let mut next = state.clone();
    next.date = Some(resolved);
    if !clock.is_empty() {
        // An embedded clock supersedes the earlier time token.
        let (hour, minute, second) = parse_clock(clock)?;
        next.set_clock(hour, minute, second)?;
        next.time_text.clear();
    }
    next.raw_date = token.to_string();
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
    if !matches!(unit, 'S' | 'N' | 'H' | 'D') {
        return Err(format!("unsupported SHEF relative date unit `{unit}`"));
    }
    // Keep the unit so that 24 elapsed hours are not mistaken for a calendar day.
    let interval = ShefInterval { unit, amount };
    // Validate replacement before discarding the previous relative control.
    let delta = interval.delta(1).ok_or("SHEF relative date overflow")?;
    state
        .local_time()
        .ok_or("SHEF relative date element has no base date")?
        .checked_add_signed(delta)
        .ok_or("SHEF relative date overflow")?;
    state.relative = Some((interval, format!("DR{rest}")));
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
        self.set_clock(
            hour.unwrap_or_else(|| self.time.map_or(24, |time| time.hour())),
            minute.unwrap_or_else(|| self.time.map_or(0, |time| time.minute())),
            second.unwrap_or_else(|| self.time.map_or(0, |time| time.second())),
        )
    }

    /// Preserve the source date when the clock denotes end of day.
    fn set_clock(&mut self, hour: u32, minute: u32, second: u32) -> Result<(), String> {
        self.time = match (hour, minute, second) {
            (24, 0, 0) => None,
            _ => Some(
                NaiveTime::from_hms_opt(hour, minute, second)
                    .ok_or_else(|| "invalid SHEF observation time".to_string())?,
            ),
        };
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
fn state_with_offset(base: &TimeState, interval: ShefInterval, index: usize) -> Option<TimeState> {
    // Keep a missing base date unresolved on every observation.
    // A series is always measured from its anchor, not the preceding row.
    let mut next = base.clone();
    if let Some(date) = base.date {
        // Validate signed arithmetic even when the zone cannot be resolved.
        let delta = interval.delta(index)?;
        if interval.unit == 'D' {
            next.date = Some(date.checked_add_signed(delta)?);
        } else {
            base.local_time()?.checked_add_signed(delta)?;
            next.series_elapsed = delta;
        }
    }
    Some(next)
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
    } else if upper.len() >= 2 && upper.is_ascii() {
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
        "HA" | "HC" | "HG" | "HF" | "HP" | "HN" | "HD" => Some(if si { "m" } else { "ft" }),
        // SHEF Table 1 encodes English flow in thousands of cubic feet per second.
        "QR" | "QI" | "QD" | "QS" => Some(if si { "m3/s" } else { "kcfs" }),
        "QF" => Some(if si { "km/h" } else { "mph" }),
        "US" => Some(if si { "m/s" } else { "mph" }),
        "UP" if !si => Some("mph"),
        "UD" => Some("deg"),
        "XR" => Some("%"),
        "RW" => Some("W/m2"),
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
    // Unknown one-letter zones are retained for the unsupported-zone diagnostic.
    (token.len() == 1 && token.as_bytes()[0].is_ascii_alphabetic())
        || zone_minutes(&token.to_ascii_uppercase()).is_some()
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
pub(super) fn parse_date_token(token: &str, reference_time: DateTime<Utc>) -> Option<NaiveDate> {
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

/// Decode NWS 10-944 creation dates with optional hour and minute, including end-of-day 24.
fn creation_day(digits: &str, reference: DateTime<Utc>) -> Option<NaiveDate> {
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Years are present only when the clock includes minutes.
    let (day, clock) = digits.split_at(match digits.len() {
        4 | 6 | 8 => 4,
        10 | 12 => digits.len() - 4,
        _ => return None,
    });
    // Creation time never replaces observation time.
    let date = parse_date_token(day, reference)?;
    match clock {
        "" => Some(date),
        "24" | "2400" => date.succ_opt(),
        _ if clock[..2].parse::<u8>().ok()? < 24
            && (clock.len() == 2 || clock[2..].parse::<u8>().ok()? < 60) =>
        {
            Some(date)
        }
        _ => None,
    }
}

/// Use explicit creation years for month-day reports without overwriting fully dated series.
fn resolve_creation(
    state: &mut TimeState,
    fields: &str,
    reference: DateTime<Utc>,
    line: &str,
    issues: &mut Vec<ProductParseIssue>,
) {
    // A fully dated report can be old when the bulletin is retransmitted.
    let anchor = if state.raw_date.len() > 4 {
        state.date.unwrap_or(reference.date_naive())
    } else {
        reference.date_naive()
    };
    for field in fields
        .split('/')
        .map(str::trim)
        .filter(|s| s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("DC")))
    {
        // The first resolvable year is available before relative date controls run.
        let digits = &field[2..];
        // Report each timing problem only once in long multi-station bulletins.
        let (code, message) = if let Some(created) =
            creation_day(digits, anchor.and_time(reference.time()).and_utc())
        {
            if digits.len() > 8
                && state.raw_date.len() == 4
                && state.raw_date.bytes().all(|b| b.is_ascii_digit())
            {
                state.date = parse_date_token(
                    &state.raw_date,
                    created.and_time(reference.time()).and_utc(),
                );
            }
            if (created - anchor).num_days().abs() <= 366 {
                continue;
            }
            (
                "shef_creation_date_mismatch",
                "Creation date differs from the report or bulletin date by more than 366 days.",
            )
        } else {
            (
                "invalid_shef_creation_time",
                "Cannot resolve the creation date and time. Verify the report date before using the values.",
            )
        };
        if !issues.iter().any(|i| i.code == code) {
            issues.push(shef_issue(code, message, line));
        }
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

/// Parses a fixed-width unsigned component from a control element.
fn parse_digits(text: &str, expected_len: usize) -> Result<u32, String> {
    if text.len() != expected_len || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("invalid SHEF numeric field `{text}`"));
    }
    text.parse::<u32>()
        .map_err(|_| format!("invalid SHEF numeric field `{text}`"))
}

/// Parses `hh`, `hhmm`, or `hhmmss` clock digits.
pub(super) fn parse_clock(rest: &str) -> Result<(u32, u32, u32), String> {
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
    fn audit_station_boundaries_and_continuation_state() {
        let text = ".A ABCD 1220 Z DH1015/HCIRG -3.11.A WXYZ 1220 Z DH1030/HCIRG -3.27\n.A1 VED 848.0/DRD+1/VEDF 852. : .A JUNK 1220 Z DH01/HG 0\n.A3 HG 5";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let rows = bulletin.unwrap().observations;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].value, ShefValue::Measured { value: -3.11 });
        assert_eq!(rows[1].station, "WXYZ");
        assert_eq!(rows[3].station, "WXYZ");
        assert_eq!(
            rows[3].observed_at.as_deref(),
            Some("2026-12-21T10:30:00+00:00")
        );
        assert!(rows[2].raw.starts_with(".A1 "));
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "unsupported_shef_encoding");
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
    fn series_continuations_retain_slots_source_and_station() {
        let text=".E VAKF1 20261228 Z DH0000/DC12280000/HCIFX/DIH1/ -2.067 -1.593 -1.038 -0.524 : comment
.E1 0.1/M ? 0.4
.e2 0.5
.E3 1
.E4 2
.E5 3
.E6 4
.E7 5
.E8 6
.E9 7
.E0 8
.E LKWF1 20261228 Z DH2300/HCIFX/DIH1/1
.E1 2
.E3 4
.A NEXT 1228 Z DH05/HG 5";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        let (extended, _) = parse_shef_bulletin(&text.replace(".E0 8", ".E10 8"), reference_time());
        assert_eq!(
            extended.unwrap().observations[15].value,
            ShefValue::Measured { value: 8.0 }
        );
        assert_eq!(
            issues.iter().map(|i| i.code).collect::<Vec<_>>(),
            ["invalid_shef_value", "unsupported_shef_encoding"]
        );
        let rows = bulletin.unwrap().observations;
        assert_eq!(rows[0].value, ShefValue::Measured { value: -2.067 });
        assert_eq!(rows[4].units.as_deref(), Some("ft"));
        assert_eq!(rows[4].raw, ".E1 0.1/M ? 0.4");
        assert_eq!(rows[5].value, ShefValue::Missing);
        assert_eq!(
            rows[6].observed_at.as_deref(),
            Some("2026-12-28T07:00:00+00:00")
        );
        assert_eq!(rows[15].station, "VAKF1");
        assert_eq!(
            rows[15].observed_at.as_deref(),
            Some("2026-12-28T16:00:00+00:00")
        );
        assert_eq!(rows[17].station, "LKWF1");
        assert_eq!(
            rows[17].observed_at.as_deref(),
            Some("2026-12-29T00:00:00+00:00")
        );
        assert_eq!(rows[18].station, "NEXT");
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
    fn relative_controls_use_the_explicit_clock_and_keep_the_last_valid_offset() {
        let text = ".A STN 1227 H DH08/DRH-03/PPT 0/DRH-06/PPQ 0/DH09/PPD 0
.E STN 1227 HS DH08/DRH-03/DRH-06/PPQ/DIH01/1/2
.B HFO 1227 H DH08/DRH-03/PPT/DRHXX/PPQ
MKAH1 1/2
PLRH1 DRH-06 1/2
.END";
        let (bulletin, issues) =
            parse_shef_bulletin(text, Utc.with_ymd_and_hms(2026, 12, 27, 18, 0, 0).unwrap());
        assert_eq!(issues.len(), 1, "{issues:?}");
        assert_eq!(issues[0].code, "invalid_shef_time_element");
        let obs = bulletin.unwrap().observations;
        assert_eq!(obs.len(), 9);
        for (entry, hour) in obs.iter().zip([15, 12, 19, 12, 13, 15, 15, 12, 12]) {
            assert_eq!(
                entry.observed_at.as_ref(),
                Some(&format!("2026-12-27T{hour}:00:00+00:00"))
            );
        }
    }

    #[test]
    fn airport_outage_requires_a_paired_comment_and_a_matching_block_note() {
        let header = ".B HFO 1227 H DH10 /DRH-01/PPH";
        let row = "HNL : Honolulu Airport (ASOS)   See note at bottom :";
        let note = "Service Note\nDue to software decoder issues, rainfall totals for Honolulu Airport (PHNL)\nand Kalaeloa Airport (PHJR) are temporarily unavailable.";
        let parse = |s: &str| {
            parse_shef_bulletin(s, Utc.with_ymd_and_hms(2026, 12, 27, 20, 32, 0).unwrap())
        };
        let valid = format!("{header}\n{row}\nRAIN M\n.END\n\n{note}");
        let (report, issues) = parse(&valid);
        assert!(issues.is_empty(), "{issues:?}");
        assert_eq!(report.unwrap().observations.len(), 1);
        for damaged in [
            valid.replace("(PHNL)", "(PHNLX)"),
            valid.replace("HNL :", "HJR :"),
            valid.replace("temporarily unavailable", "now available"),
            valid.replace("Service Note", "Update"),
            valid.replace(".END\n", ""),
            valid.replace(".END\n", &format!(".END\n{header}\n.END\n")),
            valid.replace(".END\n", "$$\n.END\n"),
            valid.replace("bottom :", "bottom"),
            valid.replace("bottom :", "bottom : : extra :"),
            valid.replace("bottom :", "bottom :, TEST 0"),
            valid.replace("PPH", "HG"),
        ] {
            let (_, issues) = parse(&damaged);
            assert!(
                issues.iter().any(|i| i.code == "invalid_shef_body_row"
                    && i.line.as_deref().is_some_and(|l| l.starts_with('H'))),
                "{damaged}: {issues:?}"
            );
        }
        let (data, issues) = parse(&valid.replace("bottom :", "bottom : 0.00"));
        assert!(issues.is_empty());
        assert_eq!(
            data.unwrap().observations[0].value,
            ShefValue::Measured { value: 0.0 }
        );
    }

    #[test]
    fn comments_do_not_supply_missing_values_and_dm_overrides_the_clock() {
        let text = ".B HFO 1227 H DH 10 /DRH-01/PPH\nMKAH1 0.00\nHNL : Honolulu Airport See note at bottom :\nHJR : no, report : , RAIN M\nADAM4 DM12271245/ 8.59\n.END";
        let (bulletin, issues) =
            parse_shef_bulletin(text, Utc.with_ymd_and_hms(2026, 12, 27, 20, 32, 0).unwrap());
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert!(
            issues
                .iter()
                .all(|issue| issue.code == "invalid_shef_body_row")
        );
        let rows = bulletin.unwrap().observations;
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[0].observed_at.as_deref(),
            Some("2026-12-27T19:00:00+00:00")
        );
        assert_eq!(rows[1].station, "RAIN");
        assert_eq!(rows[1].value, ShefValue::Missing);
        assert_eq!(
            rows[2].observed_at.as_deref(),
            Some("2026-12-27T22:45:00+00:00")
        );
    }

    #[test]
    fn hfo_rainfall_resolves_commented_rows_and_independent_offsets() {
        let row = "MKAH1 : Makaha Ridge (RAWS)         :    0.00  /  0.00  /  0.10  /  0.25";
        let input = format!(
            ".B HFO  1227 H  DH08 /DRH-03/PPT/DRH-06/PPQ/DRH-12/PPK/DRH-24/PPD\n:\n{row}\nPLRH1 : Puu Lua, RAWS : M/T/0.01/0.03 : comment\n.END"
        );
        let (bulletin, issues) = parse_shef_bulletin(
            &input,
            Utc.with_ymd_and_hms(2026, 12, 27, 18, 0, 0).unwrap(),
        );
        assert!(issues.is_empty(), "{issues:?}");
        let obs = bulletin.expect("HFO rainfall observations").observations;
        assert_eq!(obs.len(), 8);
        for (i, (parameter, utc, value)) in [
            ("PPT", "2026-12-27T15:00:00+00:00", 0.0),
            ("PPQ", "2026-12-27T12:00:00+00:00", 0.0),
            ("PPK", "2026-12-27T06:00:00+00:00", 0.10),
            ("PPD", "2026-12-26T18:00:00+00:00", 0.25),
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(obs[i].station, "MKAH1");
            assert_eq!(obs[i].raw, row);
            assert_eq!(obs[i].time_zone.as_deref(), Some("H"));
            assert_eq!(obs[i].parameter, parameter);
            assert_eq!(obs[i].observed_at.as_deref(), Some(utc));
            assert_eq!(obs[i].value, ShefValue::Measured { value });
        }
        assert_eq!(obs[4].value, ShefValue::Missing);
        assert_eq!(obs[5].value, ShefValue::Trace);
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
        assert_eq!(
            lvn.observed_at.as_deref(),
            Some("2026-10-10T13:00:00+00:00")
        );
        assert_eq!(lvn.time_zone.as_deref(), Some("C"));
        assert!(issues.is_empty(), "{issues:?}");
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
        assert_eq!(
            bulletin.observations[1].observed_at.as_deref(),
            Some("2027-03-01T14:00:00+00:00")
        );
        assert!(issues.is_empty(), "{issues:?}");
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
    fn local_zone_defaults_roll_over_only_without_a_clock_override() {
        let text = ".A STN 20261231 C HG 1/DH07/HG 2/DH24/HG 3/DH00/HG 4
.A STN 20261231 HG 5
.A STN 20261231 M DM010204/HG 6";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        assert!(issues.is_empty(), "{issues:?}");
        let rows = bulletin.expect("six readings").observations;
        assert_eq!(
            rows.iter()
                .map(|o| o.observed_at.as_deref().unwrap())
                .collect::<Vec<_>>(),
            [
                "2027-01-01T06:00:00+00:00",
                "2026-12-31T13:00:00+00:00",
                "2027-01-01T06:00:00+00:00",
                "2026-12-31T06:00:00+00:00",
                "2026-12-31T12:00:00+00:00",
                // DM replaces the month and day, not the header year.
                "2026-01-02T11:00:00+00:00"
            ]
        );
    }

    #[test]
    fn local_zone_transition_rules_distinguish_calendar_and_elapsed_time() {
        let text = ".E STN 20260308 E DH01/HG/DIH1/1/2/3
.B TOP 20261031 C DH08/HG/DRH+24/HG/DRD+1/HG
STN1 1/2/3
.END
.A STN 20261101 E DH0130/HG 1/DH02/HG 2/DRH+1/HG 3/DH0201/HG 4
.E STN 20260307 M DH09/HG/DID1/1/2";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        assert!(issues.is_empty(), "{issues:?}");
        let rows = bulletin.expect("transition observations").observations;
        assert_eq!(
            rows.iter()
                .map(|o| o.observed_at.as_deref().unwrap())
                .collect::<Vec<_>>(),
            [
                "2026-03-08T06:00:00+00:00",
                "2026-03-08T07:00:00+00:00",
                "2026-03-08T08:00:00+00:00",
                "2026-10-31T13:00:00+00:00",
                "2026-11-01T13:00:00+00:00",
                "2026-11-01T14:00:00+00:00",
                "2026-11-01T05:30:00+00:00",
                "2026-11-01T06:00:00+00:00",
                "2026-11-01T07:00:00+00:00",
                "2026-11-01T07:01:00+00:00",
                "2026-03-07T16:00:00+00:00",
                "2026-03-08T15:00:00+00:00"
            ]
        );
    }

    #[test]
    fn local_zone_transition_gap_keeps_the_value_but_not_an_invented_utc_time() {
        for (clock, utc) in [
            ("0200", Some("2026-03-08T08:00:00+00:00")),
            ("0201", None),
            ("0300", None),
            ("0301", Some("2026-03-08T08:01:00+00:00")),
        ] {
            let text = format!(".A STN 20260308 C DH{clock}/HG 1/PP 3");
            let (bulletin, issues) = parse_shef_bulletin(&text, reference_time());
            let rows = bulletin.expect("preserve values").observations;
            assert_eq!(rows.len(), 2);
            assert!(
                rows.iter().all(|o| o.observed_at.as_deref() == utc),
                "{clock}"
            );
            assert_eq!(issues.len(), usize::from(utc.is_none()));
            assert!(issues.iter().all(|i| i.code == "invalid_shef_time_element"));
        }
    }

    #[test]
    fn unsupported_zone_keeps_values_and_diagnostic() {
        let (bulletin, issues) =
            parse_shef_bulletin(".A STN 1120 X DH08/HG 5.75/PP 2.15", reference_time());
        let rows = bulletin.expect("unknown zone").observations;
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|o| o.observed_at.is_none() && o.time_zone.as_deref() == Some("X"))
        );
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "unsupported_shef_time_zone");
    }

    #[test]
    fn rejects_unsupported_format_and_keeps_valid_statement() {
        let text = ".AR1 TEST1 0102 Z DH08/HG 5.0\n.A TEST1 0102 Z DH08/HG 6.0\n.G BAD\n";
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
            assert_eq!(
                observation.observed_at.as_deref(),
                Some("2027-01-15T11:00:00+00:00")
            );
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
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn units_match_the_shef_physical_element_table() {
        // SHEF manual, Table 1: a river value of 0.926 kcfs means 926 cubic feet per second.
        let text = ".A COOA2 20261227 DH1815/QRIRZZ 0.926000/QI 1.2/QD 1/QS 2/QF 7/US 4/UP 5/UD 267/XR 45/RW 200/HA 8/DUS/QR 15/QF 2/US 3/HA 4";
        let (bulletin, issues) = parse_shef_bulletin(text, reference_time());
        assert!(issues.is_empty(), "{issues:?}");
        let observations = bulletin.unwrap().observations;
        assert_eq!(observations[0].value, ShefValue::Measured { value: 0.926 });
        let units: Vec<_> = observations
            .iter()
            .map(|o| o.units.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(
            units,
            [
                "kcfs", "kcfs", "kcfs", "kcfs", "mph", "mph", "mph", "deg", "%", "W/m2", "ft",
                "m3/s", "km/h", "m/s", "m"
            ]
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
        assert_eq!(bulletin.observations[3].raw_time, "DY26010212 Z");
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
