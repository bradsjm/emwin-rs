//! Parsing for MOS guidance bulletins.

use chrono::{DateTime, TimeDelta, Timelike, Utc};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MosBulletin {
    pub sections: Vec<MosSection>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MosSection {
    pub station: String,
    pub model: String,
    pub runtime: String,
    pub forecasts: Vec<MosForecastRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MosForecastRow {
    pub valid: String,
    pub values: BTreeMap<String, String>,
}

pub(crate) fn parse_mos_bulletin(text: &str, reference_time: DateTime<Utc>) -> Option<MosBulletin> {
    let normalized = strip_control_chars(text);
    if normalized
        .lines()
        .any(|line| line.trim_start().starts_with(".B "))
    {
        return parse_ftp_bulletin(&normalized, reference_time);
    }
    let sections = split_sections(&normalized)?
        .into_iter()
        .filter_map(|section| parse_section(&section))
        .collect::<Vec<_>>();
    (!sections.is_empty()).then_some(MosBulletin { sections })
}

fn split_sections(text: &str) -> Option<Vec<String>> {
    let mut sections = Vec::new();
    let mut current = Vec::new();
    for line in text.lines() {
        let sanitized = sanitize_section_line(line);
        if parse_section_header(sanitized).is_some() && !current.is_empty() {
            sections.push(current.join("\n"));
            current.clear();
        }
        current.push(sanitized);
    }
    if !current.is_empty() {
        sections.push(current.join("\n"));
    }
    (!sections.is_empty()).then_some(sections)
}

fn parse_section(section: &str) -> Option<MosSection> {
    let lines = section.lines().collect::<Vec<_>>();
    let header = parse_section_header(sanitize_section_line(lines.first()?))?;
    let station = header.station;
    let mut model = header.model;
    let mos_name = header.mos_name;
    if mos_name == "LAMP" {
        model = "LAV".to_string();
    } else if model == "GFSX" {
        model = "MEX".to_string();
    } else if model == "NBM" {
        model = mos_name.clone();
    }
    // Keep the initialization minutes for models with half-hour cycles.
    let runtime = format!(
        "{}-{:02}-{:02}T{}:{}:00Z",
        header.year,
        header.month,
        header.day,
        &header.hhmm[..2],
        &header.hhmm[2..]
    );
    // Resolve each station's axis against its own initialization time.
    let init = DateTime::parse_from_rfc3339(&runtime)
        .ok()?
        .with_timezone(&Utc);
    // Pair the valid times with the printed column ends.
    let (times, data_lines) = parse_hour_axis(&lines, init)?;
    let mut forecasts: Vec<MosForecastRow> = times
        .iter()
        .map(|(ts, _)| MosForecastRow {
            valid: ts.to_rfc3339(),
            values: BTreeMap::new(),
        })
        .collect::<Vec<_>>();
    for line in data_lines.iter().copied() {
        if line.len() < 3 || !line.is_ascii() {
            continue;
        }
        // Calendar and auxiliary clock rows are not forecast variables.
        let name = remap_var(line[..3].trim().replace('/', "_"));
        if name.is_empty() || name == "UTC" || line.ends_with("CLIMO") {
            continue;
        }
        // A paired thunderstorm probability spans two columns, ending at the second time.
        if matches!(name.as_str(), "T06" | "T12") && line.contains('/') {
            for (index, pair) in times.windows(2).enumerate() {
                // The slash occupies the first byte of the second cell.
                let column = pair[0].1;
                if line.as_bytes().get(column) != Some(&b'/') {
                    continue;
                }
                // Read the two adjacent percentage fields without shifting either to another hour.
                let start = if index == 0 { 3 } else { times[index - 1].1 };
                let Some(left) = line.get(start..column) else {
                    continue;
                };
                let Some(right) = line.get(column + 1..pair[1].1) else {
                    continue;
                };
                forecasts[index + 1]
                    .values
                    .insert(name.clone(), format!("{}/{}", left.trim(), right.trim()));
            }
            continue;
        }
        // Blank cells must not move later values into earlier forecasts.
        let mut start = 3;
        for ((_, end), forecast) in times.iter().zip(&mut forecasts) {
            // Each field is right-aligned and bars mark day boundaries.
            let value = line
                .get(start..(*end).min(line.len()))
                .unwrap_or_default()
                .trim_matches([' ', '|']);
            if !value.is_empty() {
                forecast.values.insert(name.clone(), value.to_owned());
            }
            start = *end;
        }
    }
    Some(MosSection {
        station,
        model,
        runtime,
        forecasts,
    })
}

/// Read the SHEF date controls and ordered maximum/minimum columns of an FTP forecast.
fn parse_ftp_bulletin(text: &str, reference_time: DateTime<Utc>) -> Option<MosBulletin> {
    // Keep station rows separate from numbered continuations of the header.
    let mut data_lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .peekable();
    // Only the initial statement supplies a model and base date.
    let mut header = data_lines.next()?.strip_prefix(".B ")?.split_whitespace();
    // Preserve native model names.
    let model = header.next()?.to_owned();
    // Resolve across year boundaries instead of forcing the current calendar year.
    let date = super::shef::parse_date_token(header.next()?, reference_time)?;
    // Header continuations repeat only the designator, not the base time.
    let mut controls = header.collect::<String>();
    while data_lines.peek().is_some_and(|line| line.starts_with(".B")) {
        // Only numbered continuation lines belong to this table.
        let (tag, tail) = data_lines.next()?.split_once(char::is_whitespace)?;
        tag.strip_prefix(".B")?.parse::<u32>().ok()?;
        controls.push_str(tail.trim());
    }
    // DH indicates the forecast clock, while DC identifies model creation.
    let mut fields = controls.split('/');
    // Use the same clock grammar as the station product decoder.
    let (hour, minute, second) =
        super::shef::parse_clock(fields.next()?.strip_prefix("DH")?).ok()?;
    // Apply each DRD independently relative to this first forecast.
    let base_date = date.and_hms_opt(hour, minute, second)?.and_utc();
    // The creation date precedes an hour or hour and minute.
    let (created, time) = fields.next()?.strip_prefix("DC")?.split_at_checked(4)?;
    // A truncated control must not silently default to midnight.
    let (hour, minute, second) = super::shef::parse_clock(time).ok()?;
    // Preserve the printed minutes.
    let runtime = super::shef::parse_date_token(created, reference_time)?
        .and_hms_opt(hour, minute, second)?
        .and_utc()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    // When the table declares columns, require complete pairs rather than inventing an order.
    let mut days = Vec::new();
    // The first pair belongs to the base date.
    let mut offset = 0;
    while let Some(field) = fields.next() {
        if let Some(value) = field.strip_prefix("DRD") {
            offset = value.parse::<i64>().ok()?;
        } else if field == "TAIFBX" && fields.next()? == "TAIFBN" {
            days.push(offset);
        } else {
            return None;
        }
    }
    let mut sections = Vec::new();
    for line in data_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('.') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(station) = parts.next() else {
            continue;
        };
        let Some(value_text) = parts.next() else {
            continue;
        };
        let station = station.to_string();
        let values = value_text.split('/').collect::<Vec<_>>();
        if values.len() < 2
            || values.len() % 2 != 0
            || (!days.is_empty() && values.len() / 2 > days.len())
        {
            continue;
        }
        let mut forecasts = Vec::new();
        for (idx, pair) in values.chunks(2).enumerate() {
            // Short headers without parameter declarations imply consecutive daily pairs.
            let offset = days.get(idx).copied().unwrap_or(idx as i64);
            // Skip unrepresentable durations instead of overflowing.
            let valid = base_date
                .checked_add_signed(TimeDelta::try_days(offset)?)?
                .to_rfc3339();
            let mut map = BTreeMap::new();
            map.insert("TAIFBX".to_string(), pair[0].to_string());
            map.insert("TAIFBN".to_string(), pair[1].to_string());
            forecasts.push(MosForecastRow { valid, values: map });
        }
        sections.push(MosSection {
            station,
            model: model.clone(),
            runtime: runtime.clone(),
            forecasts,
        });
    }
    (!sections.is_empty()).then_some(MosBulletin { sections })
}

/// Each forecast time is paired with its printed right column.
type HourAxis = Vec<(DateTime<Utc>, usize)>;

/// Resolve the hour represented by each right-aligned data column.
fn parse_hour_axis<'a>(
    lines: &'a [&'a str],
    init: DateTime<Utc>,
) -> Option<(HourAxis, &'a [&'a str])> {
    // Explicit lead times take precedence over the auxiliary UTC row.
    let (label, index) = ["FHR", "HR", "UTC"].into_iter().find_map(|label| {
        lines
            .iter()
            .position(|line| line.split_whitespace().next() == Some(label))
            .map(|index| (label, index))
    })?;
    // Preserve byte offsets across whitespace and day boundaries.
    let axis = lines[index];
    // Each nonempty field after the label is a decimal hour.
    let hours = super::table_fields(axis)
        .skip(1)
        .map(|(field, end)| Some((field.parse::<u32>().ok()?, end)))
        .collect::<Option<Vec<_>>>()?;
    // Extended HR tables count lead hours, while clock tables wrap at midnight.
    let elapsed = label == "FHR" || (label == "HR" && hours.iter().any(|(hour, _)| *hour >= 24));
    // Compact HR tables lack the padding of a three-character variable name.
    let shift = usize::from(hours.first()?.1 == 5 && label == "HR");
    // Advance from the last clock rather than continually restarting at day one.
    let mut previous = init;
    // Forecast grid times fall on the hour even for a half-hour initialization.
    let base = init.with_minute(0)?;
    // Preserve positions along with the resolved times.
    let mut times = Vec::with_capacity(hours.len());
    for (hour, end) in hours {
        // Calendar overflow or invalid clock hours invalidate this axis.
        let time = if elapsed {
            base.checked_add_signed(TimeDelta::hours(i64::from(hour)))?
        } else {
            // The first time may be initialization itself.
            let clock = previous.with_minute(0)?.with_hour(hour)?;
            if clock < previous || (!times.is_empty() && clock == previous) {
                clock.checked_add_signed(TimeDelta::days(1))?
            } else {
                clock
            }
        };
        times.push((time, end + shift));
        previous = time;
    }
    Some((times, &lines[index + 1..]))
}

fn strip_control_chars(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_ascii_control() || ch.is_ascii_whitespace())
        .collect()
}

fn sanitize_section_line(line: &str) -> &str {
    line.trim_start_matches(|ch: char| {
        !ch.is_ascii_alphanumeric() && !ch.is_ascii_whitespace() && ch != '.'
    })
    .trim()
}

fn remap_var(name: String) -> String {
    match name.as_str() {
        "X_N" => "N_X".to_string(),
        "WND" => "WSP".to_string(),
        "WGS" => "GST".to_string(),
        _ => name,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SectionHeader {
    station: String,
    model: String,
    mos_name: String,
    month: u8,
    day: u8,
    year: i32,
    hhmm: String,
}

fn parse_section_header(line: &str) -> Option<SectionHeader> {
    let tokens = line.split_whitespace().collect::<Vec<_>>();
    let station = tokens.first()?.to_string();
    let model = tokens.get(1)?.to_string();
    let (mos_index, mos_name) = match tokens.get(2).copied() {
        Some(version) if version.starts_with('V') => (3, *tokens.get(3)?),
        Some(name) => (2, name),
        None => return None,
    };
    if tokens.get(mos_index + 1).copied() != Some("GUIDANCE") {
        return None;
    }
    let date = *tokens.get(mos_index + 2)?;
    let hhmm = tokens.get(mos_index + 3)?.to_string();
    if tokens.get(mos_index + 4).copied() != Some("UTC")
        || hhmm.len() != 4
        || !hhmm.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let (month, day, year) = date
        .split('/')
        .collect::<Vec<_>>()
        .as_slice()
        .try_into()
        .ok()
        .and_then(|[month, day, year]: [&str; 3]| {
            Some((
                month.parse::<u8>().ok()?,
                day.parse::<u8>().ok()?,
                year.parse::<i32>().ok()?,
            ))
        })?;

    Some(SectionHeader {
        station,
        model,
        mos_name: mos_name.to_string(),
        month,
        day,
        year,
        hhmm,
    })
}

#[cfg(test)]
mod tests {
    use super::{
        parse_hour_axis, parse_mos_bulletin, parse_section, parse_section_header, split_sections,
        strip_control_chars,
    };
    use chrono::Utc;

    #[test]
    fn parses_local_standard_mos_section() {
        let text = "\
KBCK NAM MET GUIDANCE 03/10/2026 0000 UTC
HR 00 03 06
TMP 20 21 22
WND 05 06 07";
        let bulletin = parse_mos_bulletin(text, Utc::now()).expect("mos bulletin");
        assert_eq!(bulletin.sections.len(), 1);
        assert_eq!(bulletin.sections[0].station, "KBCK");
        assert!(bulletin.sections[0].forecasts[0].values.contains_key("TMP"));
        assert!(bulletin.sections[0].forecasts[0].values.contains_key("WSP"));
    }

    #[test]
    fn audit_ftp_dates_and_paired_thunderstorm_columns() {
        let reference = "2026-12-31T22:00:00Z".parse().unwrap();
        let ftp =
            ".B NMC 0101 DH12/DC12312130/TAIFBX/TAIFBN\n.B1 /DRD+2/TAIFBX/TAIFBN\nAHP 37/30/38/31";
        let guidance = parse_mos_bulletin(ftp, reference).unwrap();
        let section = &guidance.sections[0];
        assert_eq!(section.runtime, "2026-12-31T21:30:00Z");
        assert_eq!(section.forecasts[0].valid, "2027-01-01T12:00:00+00:00");
        assert_eq!(section.forecasts[1].valid, "2027-01-03T12:00:00+00:00");
        let input =
            "KFOZ NAM MOS GUIDANCE 08/12/2017 1200 UTC\nHR   18 21 00 03 06\nT06      3/ 0 14/ 2";
        let rows = parse_section(input).unwrap().forecasts;
        assert!(!rows[1].values.contains_key("T06"));
        assert_eq!(rows[2].values["T06"], "3/0");
        assert_eq!(rows[4].values["T06"], "14/2");
    }

    #[test]
    fn parses_local_ftp_mos_section() {
        let text = "\
.B FTP 0310 DH06/DC03100600
AHP 12/08/13/09";
        let bulletin = parse_mos_bulletin(text, Utc::now()).expect("ftp mos bulletin");
        assert!(!bulletin.sections.is_empty());
        assert_eq!(bulletin.sections[0].station, "AHP");
        assert!(
            bulletin.sections[0].forecasts[0]
                .values
                .contains_key("TAIFBX")
        );
    }

    #[test]
    fn parses_mexafg_fixture() {
        let text = "\
PAOR GFSX MEX GUIDANCE 03/10/2026 0000 UTC
UTC 00 06 12
TMP 10 12 14
WND 05 06 07";
        let normalized = strip_control_chars(text);
        let sections = split_sections(&normalized).expect("mexafg sections");
        let lines = sections[0].lines().collect::<Vec<_>>();
        let header = parse_section_header(lines[0]).expect("mexafg header");
        let (_, data_lines) = parse_hour_axis(&lines, Utc::now()).expect("mexafg axis");
        let section = parse_section(&sections[0]).expect("mexafg section");
        let bulletin = parse_mos_bulletin(text, Utc::now()).expect("mexafg bulletin");

        assert_eq!(header.station, "PAOR");
        assert!(!data_lines.is_empty());
        assert_eq!(bulletin.sections.len(), 1);
        assert_eq!(section.station, "PAOR");
        assert_eq!(bulletin.sections[0].station, "PAOR");
        assert_eq!(bulletin.sections[0].model, "MEX");
        assert!(!bulletin.sections[0].forecasts.is_empty());
    }

    #[test]
    fn audit_mos_axes_and_damaged_rows() {
        let sparse = parse_section(
            "KBCK NAM MET GUIDANCE 03/10/2026 1800 UTC\nFHR  06| 12  18\nN/X    | 30  42",
        )
        .unwrap();
        assert!(!sparse.forecasts[0].values.contains_key("N_X"));
        assert_eq!(sparse.forecasts[1].values["N_X"], "30");
        let input = "KBCK NAM MET GUIDANCE 03/10/2026 1800 UTC\nFHR 06 30\nTMP 22 24";
        let section = parse_section(input).unwrap();
        assert_eq!(section.forecasts[1].valid, "2026-03-12T00:00:00+00:00");
        let input = input
            .replace("FHR 06 30", "HR 21 00 12 00")
            .replace("TMP", "abé 3\nTMP");
        let section = parse_section(&input).unwrap();
        assert_eq!(section.forecasts[3].valid, "2026-03-12T00:00:00+00:00");
        assert_eq!(section.forecasts[0].values["TMP"], "22");
    }

    #[test]
    fn audit_rejects_bad_mos_clock() {
        assert!(parse_section_header("KBCK NAM MET GUIDANCE 03/10/2026 1€ UTC").is_none());
    }

    #[test]
    fn preserves_nbx_model_identity() {
        let text = "\
CWCD NBM V3.2 NBX GUIDANCE 07/22/2020 1400 UTC
UTC 00 12
FHR 202 214
TMP 83 61
WSP 09 06";
        let bulletin = parse_mos_bulletin(text, Utc::now()).expect("nbx bulletin");

        assert!(!bulletin.sections.is_empty());
        assert!(
            bulletin
                .sections
                .iter()
                .all(|section| section.model == "NBX")
        );
    }
}
