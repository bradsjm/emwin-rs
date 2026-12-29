//! Tabular state forecast decoding preserves printed periods and missing values.

use crate::ProductParseIssue;
use serde::Serialize;

/// Parsed tabular state forecast with printed metadata, periods and station groups.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SftBulletin {
    /// Forecast area printed after the title marker.
    pub area: Option<String>,
    /// Issuing office line as printed.
    pub office: Option<String>,
    /// Issue time line as printed.
    pub issued: Option<String>,
    /// Forecast column periods in transmission order.
    pub periods: Vec<SftPeriod>,
    /// Regional station groups in transmission order.
    pub sections: Vec<SftSection>,
}

/// Printed day and date labels for one forecast column.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SftPeriod {
    /// Weekday label such as `Thu`.
    pub day: String,
    /// Month and day label such as `Mar 12`.
    pub date: String,
}

/// Regional group introduced by a dotted heading or containing leading stations.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SftSection {
    /// Heading text without surrounding dots when a heading was present.
    pub name: Option<String>,
    /// Station forecasts in source order.
    pub stations: Vec<SftStation>,
}

/// Station name with one forecast slot per printed forecast period.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SftStation {
    /// Printed station or city name.
    pub name: String,
    /// Column forecasts in source order.
    pub forecasts: Vec<SftForecast>,
}

/// Weather, temperatures and precipitation probabilities for one column.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SftForecast {
    /// Predominant daytime weather, or `None` when the source prints `MM`.
    pub weather: Option<String>,
    /// Early morning low temperature in printed units, or `None` for `MM`.
    pub low: Option<i16>,
    /// Daytime high temperature in printed units, or `None` for `MM`.
    pub high: Option<i16>,
    /// Nighttime precipitation probability percent, or `None` for `MM`.
    pub precip_night_percent: Option<u8>,
    /// Daytime precipitation probability percent, or `None` for `MM`.
    pub precip_day_percent: Option<u8>,
    /// Forecast precipitation in inches from midnight to midnight when printed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub precip_inches: Option<f64>,
}

/// Month names accepted in the printed date header row.
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Return the printed area and the first metadata line after the title.
fn forecast_area<'a>(lines: &[&'a str]) -> Option<(&'a str, usize)> {
    for (index, line) in lines.iter().enumerate() {
        if let Some(area) = after_label(line, "Tabular State Forecast for ")
            .or_else(|| after_label(line, "Tabular Forecast for "))
        {
            return Some((area.trim(), index + 1));
        }
        // Use the office line to distinguish a wrapped area from an incomplete title.
        if line.eq_ignore_ascii_case("Tabular State Forecast for")
            && let Some([area, office, ..]) = lines.get(index + 1..)
            && after_label(office, "National Weather Service ").is_some()
        {
            return Some((area, index + 2));
        }
    }
    None
}

/// Match ASCII labels without altering the published values.
fn after_label<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    line.get(..label.len())?
        .eq_ignore_ascii_case(label)
        .then(|| &line[label.len()..])
}

/// Checks for the title and printed column header before typed routing.
pub(crate) fn looks_like(text: &str) -> bool {
    // Blank separators do not participate in the fixed header layout.
    let lines = lines(text);
    // A title alone is insufficient; the column header must also verify.
    parse_header(&lines).is_some_and(|(_, start)| forecast_area(&lines[..start - 3]).is_some())
}

/// Collects non-empty lines before the end-of-product marker.
fn lines(text: &str) -> Vec<&str> {
    // Preserve source order after trimming surrounding whitespace.
    text.lines()
        .map(str::trim)
        .take_while(|line| *line != "$$")
        .filter(|line| !line.is_empty())
        .collect()
}

/// Parses the `FCST` label row, day row and date row into forecast periods.
fn parse_header(lines: &[&str]) -> Option<(Vec<SftPeriod>, usize)> {
    // The header needs at least the label, day and date rows.
    let mut index = 0;
    while index + 2 < lines.len() {
        // Split the repeated column labels to determine the column count.
        let labels = lines[index].split_whitespace().collect::<Vec<_>>();
        // Only a repeated FCST row starts the period header.
        if labels.len() >= 2 && labels.iter().all(|label| *label == "FCST") {
            // Day and date rows must have the same column count.
            let days = lines[index + 1].split_whitespace().collect::<Vec<_>>();
            // Date labels occupy two tokens per column.
            let dates = lines[index + 2].split_whitespace().collect::<Vec<_>>();
            if days.len() == labels.len()
                && dates.len() == labels.len() * 2
                && days
                    .iter()
                    .all(|day| day.len() >= 3 && day.bytes().all(|b| b.is_ascii_alphabetic()))
            {
                // Build one period per verified day and date pair.
                let mut periods = Vec::with_capacity(labels.len());
                for (column, day) in days.iter().enumerate() {
                    // Month and day tokens are checked before accepting the column.
                    let month = dates[column * 2];
                    // Keep the printed day token so leading zeros remain intact.
                    let day_token = dates[column * 2 + 1];
                    // Day numbers must be decimal calendar days.
                    let number = day_token.parse::<u8>().ok()?;
                    if !MONTHS.iter().any(|name| name.eq_ignore_ascii_case(month))
                        || !(1..=31).contains(&number)
                    {
                        return None;
                    }
                    periods.push(SftPeriod {
                        day: (*day).to_string(),
                        date: format!("{month} {day_token}"),
                    });
                }
                return Some((periods, index + 3));
            }
        }
        index += 1;
    }
    None
}

/// Converts a slash-separated pair into optional typed values.
fn slash_pair<T, F>(
    token: &str,
    allow_omitted_left: bool,
    parse: F,
) -> Option<(Option<T>, Option<T>)>
where
    F: Fn(&str) -> Option<T>,
{
    // Both halves must be present unless an omitted left operand is permitted.
    let (first, second) = token.split_once('/')?;
    // MM is the printed missing-data marker.
    let read = |part: &str| {
        if part == "MM" {
            Some(None)
        } else {
            parse(part).map(Some)
        }
    };
    // An empty left half is accepted only where the caller permits it.
    let left = if first.is_empty() && allow_omitted_left {
        None
    } else {
        read(first)?
    };
    Some((left, read(second)?))
}

/// Parses one temperature low/high token.
fn temperature_pair(token: &str, allow_omitted_left: bool) -> Option<(Option<i16>, Option<i16>)> {
    // Printed temperatures are signed integers in the source unit.
    slash_pair(token, allow_omitted_left, |part| part.parse::<i16>().ok())
}

/// Parses one precipitation probability token and rejects out-of-range values.
fn precipitation_pair(token: &str, allow_omitted_left: bool) -> Option<(Option<u8>, Option<u8>)> {
    // Probabilities are whole percentages from zero through one hundred.
    slash_pair(token, allow_omitted_left, |part| {
        part.parse::<u8>().ok().filter(|value| *value <= 100)
    })
}

/// Returns a trimmed section heading when the line is enclosed in dots.
fn section_heading(line: &str) -> Option<String> {
    // Dotted headings delimit regional forecast groups.
    let inner = line.strip_prefix("...")?.strip_suffix("...")?.trim();
    (!inner.is_empty()).then(|| inner.to_string())
}

/// Parses four consecutive non-empty station lines for the printed forecast periods.
fn parse_station(lines: &[&str], periods: &[SftPeriod]) -> Option<SftStation> {
    // A station block is the name, weather, temperature and precipitation rows.
    let [name, weather, temperatures, precipitation, ..] = lines else {
        return None;
    };
    // Every printed forecast period needs one value in each station row.
    let columns = periods.len();
    // Blank names cannot identify a station.
    let name = name.trim();
    if name.is_empty() || section_heading(name).is_some() {
        return None;
    }
    // Each row must supply one token per forecast period.
    let weather_tokens = weather.split_whitespace().collect::<Vec<_>>();
    // Temperature tokens are slash-separated low/high pairs.
    let temperature_tokens = temperatures.split_whitespace().collect::<Vec<_>>();
    // Precipitation tokens are slash-separated night/day probability pairs.
    let precipitation_tokens = precipitation.split_whitespace().collect::<Vec<_>>();
    if weather_tokens.len() != columns
        || temperature_tokens.len() != columns
        || precipitation_tokens.len() != columns
        || weather_tokens.iter().any(|token| token.contains('/'))
    {
        return None;
    }
    // Convert matching column tokens into typed forecast slots.
    let mut forecasts = Vec::with_capacity(columns);
    for (column, ((weather, temperatures), precipitation)) in weather_tokens
        .iter()
        .zip(&temperature_tokens)
        .zip(&precipitation_tokens)
        .enumerate()
    {
        // Only the first column can omit its left half when labeled Today.
        let allow_omitted_left = column == 0
            && periods
                .first()
                .is_some_and(|period| period.day.eq_ignore_ascii_case("Today"));
        // MM marks an unknown weather condition, otherwise the token is printed.
        let weather = (*weather != "MM").then(|| (*weather).to_string());
        // Both temperature halves must parse as integers or MM.
        let (low, high) = temperature_pair(temperatures, allow_omitted_left)?;
        // Both probability halves must parse as bounded percentages or MM.
        let (precip_night_percent, precip_day_percent) =
            precipitation_pair(precipitation, allow_omitted_left)?;
        forecasts.push(SftForecast {
            weather,
            low,
            high,
            precip_night_percent,
            precip_day_percent,
            precip_inches: None,
        });
    }
    Some(SftStation {
        name: name.to_string(),
        forecasts,
    })
}

/// Parses the verified tabular layout and recovers after damaged station blocks.
pub(crate) fn parse(text: &str, issues: &mut Vec<ProductParseIssue>) -> Option<SftBulletin> {
    // Blank separators and the terminator are not part of the table.
    let lines = lines(text);
    // The verified header supplies both period columns and the data offset.
    let (periods, data_start) = parse_header(&lines)?;
    // Keep only metadata lines above the column header.
    let (printed_area, metadata_start) = forecast_area(&lines[..data_start - 3])?;
    // Preserve the published area independently of line wrapping.
    let area = Some(printed_area.to_owned());
    // Metadata starts after the complete area name.
    let mut metadata = lines[metadata_start..data_start - 3].iter().copied();
    // The office line follows the title when present.
    let mut office = None;
    // The issue line immediately follows the office line.
    let mut issued = None;
    if let Some(line) = metadata.next()
        && let Some(value) = after_label(line, "National Weather Service ")
    {
        // Keep the office description as printed.
        let value = value.trim();
        if !value.is_empty() {
            office = Some(value.to_string());
        }
        if let Some(line) = metadata.next() {
            // Keep the issue time and timezone wording verbatim.
            let value = line.trim();
            if !value.is_empty() {
                issued = Some(value.to_string());
            }
        }
    }
    // Only the explicit units legend declares a fifth station row.
    let daily_inches = lines[..data_start].iter().any(|line| {
        // Require an explicit amount unit and a complete midnight-to-midnight interval.
        let mut fields = line.split('-').map(str::trim);
        fields.next().is_some_and(|label| {
            label
                .split_ascii_whitespace()
                .any(|word| word.eq_ignore_ascii_case("precipitation"))
        }) && fields
            .next()
            .is_some_and(|unit| unit.eq_ignore_ascii_case("inches"))
            && fields
                .next()
                .is_some_and(|start| start.eq_ignore_ascii_case("12AM"))
            && fields
                .next()
                .is_some_and(|end| end.eq_ignore_ascii_case("12AM"))
            && fields.next().is_none()
    });
    // Keep the top header rows so exact repeats between sections are skipped.
    let header_lines = &lines[data_start - 3..data_start];
    // Stations are grouped under the most recent dotted heading.
    let mut sections = Vec::<SftSection>::new();
    // Track the current section index when one exists.
    let mut current_section = None;
    // Walk station blocks and resynchronize after a damaged row set.
    let mut index = data_start;
    // A bulletin needs at least one decoded station.
    let mut station_count = 0usize;
    while index < lines.len() {
        // A trailing cross-reference contains WMO product identifiers, not station data.
        if station_count > 0
            && lines.get(index + 1).is_some_and(|line| {
                line.split('-').all(|item| {
                    // Each reference pairs a six-character designator and a forecasting office.
                    let mut words = item.split_ascii_whitespace();
                    words.next().is_some_and(|id| {
                        id.len() == 6
                            && id.as_bytes()[..4].iter().all(u8::is_ascii_uppercase)
                            && id.as_bytes()[4..].iter().all(u8::is_ascii_digit)
                    }) && words.next().is_some_and(|office| {
                        office.len() == 4 && office.bytes().all(|b| b.is_ascii_uppercase())
                    }) && words.next().is_none()
                })
            })
        {
            break;
        }
        // Repeated exact heading blocks separate printed regional tables.
        if lines[index..].starts_with(header_lines) {
            index += 3;
            continue;
        }
        // A dotted heading starts a new regional section.
        if let Some(name) = section_heading(lines[index]) {
            sections.push(SftSection {
                name: Some(name),
                stations: Vec::new(),
            });
            current_section = Some(sections.len() - 1);
            index += 1;
            continue;
        }
        // Try the current line as the start of a four-line station block.
        if let Some(mut station) = parse_station(&lines[index..], &periods) {
            index += 4;
            if daily_inches {
                // Validate the whole row before attaching any amounts to their periods.
                let amounts = lines.get(index).and_then(|line| {
                    line.split_whitespace()
                        .map(|token| match token {
                            "MM" => Some(None),
                            _ => token
                                .parse::<f64>()
                                .ok()
                                .filter(|n| n.is_finite() && *n >= 0.0)
                                .map(Some),
                        })
                        .collect::<Option<Vec<_>>>()
                });
                if let Some(values) = amounts.filter(|v| v.len() == periods.len()) {
                    for (forecast, amount) in station.forecasts.iter_mut().zip(values) {
                        forecast.precip_inches = amount;
                    }
                    index += 1;
                } else if index == lines.len()
                    || section_heading(lines[index]).is_some()
                    || lines[index..].starts_with(header_lines)
                    || parse_station(&lines[index..], &periods).is_some()
                {
                    issues.push(ProductParseIssue::new(
                        "sft_parse",
                        "missing_sft_precipitation",
                        "Missing daily precipitation row for this station.",
                        Some(station.name.clone()),
                    ));
                }
            }
            // Stations before any heading share an unnamed section.
            let section_index = match current_section {
                Some(section_index) => section_index,
                None => {
                    sections.push(SftSection {
                        name: None,
                        stations: Vec::new(),
                    });
                    current_section = Some(sections.len() - 1);
                    sections.len() - 1
                }
            };
            sections[section_index].stations.push(station);
            station_count += 1;
            continue;
        }
        // Report the damaged block once and skip to the next usable boundary.
        issues.push(ProductParseIssue::new(
            "sft_parse",
            "invalid_sft_station",
            "Incomplete or unrecognized tabular state forecast station block.",
            Some(lines[index].to_string()),
        ));
        // Resynchronize on the next heading or valid station block.
        let mut next = index + 1;
        while next < lines.len() {
            if section_heading(lines[next]).is_some()
                || parse_station(&lines[next..], &periods).is_some()
            {
                break;
            }
            next += 1;
        }
        index = next;
    }
    (station_count > 0).then_some(SftBulletin {
        area,
        office,
        issued,
        periods,
        sections,
    })
}

#[cfg(test)]
mod tests {
    use super::{lines, looks_like, parse, parse_header};
    use crate::{ProductArtifact, enrich_product};

    const SFTPQ2: &str =
        include_str!("../../tests/fixtures/products/generic/tabular_state_forecast/SFTPQ2.txt");
    const SFTLWX: &str =
        include_str!("../../tests/fixtures/products/generic/tabular_state_forecast/SFTLWXDC.TXT");
    const SFTPIH: &str =
        include_str!("../../tests/fixtures/products/generic/tabular_state_forecast/SFTPIHID.TXT");

    #[test]
    fn wrapped_area_preserves_office_and_issue_time() {
        let input = "Tabular State Forecast for
The Mojave Desert and Southern Great Basin
National Weather Service Las Vegas NV
1037 AM PST Mon Dec 28 2026
FCST FCST
Today Tue
Dec 28 Dec 29
Las Vegas
Ptcldy Sunny
/54 39/57
/00 00/00";
        assert!(super::looks_like(input));
        let mut issues = Vec::new();
        let report = super::parse(input, &mut issues).unwrap();
        assert!(issues.is_empty());
        assert_eq!(
            report.area.as_deref(),
            Some("The Mojave Desert and Southern Great Basin")
        );
        assert_eq!(report.office.as_deref(), Some("Las Vegas NV"));
        assert_eq!(
            report.issued.as_deref(),
            Some("1037 AM PST Mon Dec 28 2026")
        );
        assert_eq!(report.sections[0].stations[0].forecasts[1].high, Some(57));
        assert!(!super::looks_like(
            &input.replace("The Mojave Desert and Southern Great Basin\n", "")
        ));
    }

    #[test]
    fn sacramento_tabular_title_and_local_references() {
        let input = "TABULAR FORECAST FOR NORTHERN AND CENTRAL CALIFORNIA
FCST FCST
Today Tue
Dec 28 Dec 29
Inyokern
Ptcldy Ptcldy
/55 33/55
/10 40/10
FOR MORE FORECASTS SEE
FPUS66 KEKA - FPUS66 KHNX";
        assert!(super::looks_like(input));
        let mut issues = Vec::new();
        let report = super::parse(input, &mut issues);
        assert!(issues.is_empty());
        assert_eq!(
            report.unwrap().sections[0].stations[0].forecasts[0].high,
            Some(55)
        );
    }

    #[test]
    fn parses_uppercase_pacific_headers() {
        let mut issues = Vec::new();
        let input = "TABULAR STATE FORECAST FOR EASTERN MICRONESIA
NATIONAL WEATHER SERVICE TIYAN GU
300 PM CHST MON DEC 28 2026
FCST FCST
THU FRI
DEC 31 JAN 01
POHNPEI AIRPORT
PTCLDY PTCLDY
77/88 77/88
30/20 20/20";
        let bulletin = super::parse(input, &mut issues).unwrap();
        assert_eq!(bulletin.office.as_deref(), Some("TIYAN GU"));
        assert_eq!(bulletin.periods[1].date, "JAN 01");
        assert!(issues.is_empty());
        assert!(
            super::parse(
                "FCST FCST\nTHU FRI\nDEC 31 JAN 01\nTabular State Forecast for X",
                &mut issues
            )
            .is_none()
        );
    }
    #[test]
    fn parses_archived_micronesia_tabular_state_forecast() {
        let text = SFTPQ2.lines().skip(3).collect::<Vec<_>>().join("\n");
        assert!(looks_like(&text));
        let mut issues = Vec::new();
        let bulletin = parse(&text, &mut issues).expect("sft bulletin");
        assert!(issues.is_empty());
        assert_eq!(bulletin.area.as_deref(), Some("Western Micronesia"));
        assert_eq!(bulletin.office.as_deref(), Some("Tiyan GU"));
        assert_eq!(
            bulletin.issued.as_deref(),
            Some("302 PM PWT Fri Jun 24 2022 /402 PM CHUT Fri Jun 24 2022/")
        );
        assert_eq!(bulletin.periods.len(), 7);
        assert_eq!(bulletin.periods[0].day, "Sat");
        assert_eq!(bulletin.periods[0].date, "Jun 25");
        assert_eq!(bulletin.periods[6].day, "Fri");
        assert_eq!(bulletin.periods[6].date, "Jul 01");
        assert_eq!(bulletin.sections.len(), 2);
        assert_eq!(
            bulletin.sections[0].name.as_deref(),
            Some("REPUBLIC OF PALAU")
        );
        assert_eq!(bulletin.sections[0].stations.len(), 1);
        let koror = &bulletin.sections[0].stations[0];
        assert_eq!(koror.name, "Koror");
        assert_eq!(koror.forecasts.len(), 7);
        assert_eq!(koror.forecasts[0].weather.as_deref(), Some("Ptcldy"));
        assert_eq!(koror.forecasts[0].low, Some(78));
        assert_eq!(koror.forecasts[0].high, Some(86));
        assert_eq!(koror.forecasts[0].precip_night_percent, Some(40));
        assert_eq!(koror.forecasts[0].precip_day_percent, Some(40));
        assert_eq!(koror.forecasts[6].weather.as_deref(), Some("Mocldy"));
        assert_eq!(koror.forecasts[6].high, Some(85));
        assert_eq!(
            bulletin.sections[1].stations[0].forecasts[2].precip_day_percent,
            Some(50)
        );
    }

    #[test]
    fn parses_all_archived_state_forecast_layouts() {
        for (name, fixture, sections, stations) in
            [("SFTLWX", SFTLWX, 5, 11), ("SFTPIH", SFTPIH, 3, 32)]
        {
            let text = fixture.lines().skip(3).collect::<Vec<_>>().join("\n");
            let mut issues = Vec::new();
            let bulletin = parse(&text, &mut issues).unwrap_or_else(|| panic!("{name}"));
            assert!(issues.is_empty(), "{name}");
            assert_eq!(bulletin.periods.len(), 7, "{name}");
            assert_eq!(bulletin.sections.len(), sections, "{name}");
            assert_eq!(
                bulletin
                    .sections
                    .iter()
                    .map(|section| section.stations.len())
                    .sum::<usize>(),
                stations,
                "{name}"
            );
        }
        let lwx = SFTLWX.lines().skip(3).collect::<Vec<_>>().join("\n");
        let bulletin = parse(&lwx, &mut Vec::new()).expect("sft bulletin");
        assert_eq!(
            bulletin.area.as_deref(),
            Some("Maryland and the Eastern West Virginia Panhandle")
        );
        assert_eq!(bulletin.sections[0].stations[0].name, "Baltimore");
        assert_eq!(
            bulletin.sections[4]
                .stations
                .last()
                .expect("last station")
                .name,
            "Oakland"
        );
    }

    #[test]
    fn preserves_missing_and_negative_sft_values() {
        let text = "\
Tabular State Forecast for Test Area
National Weather Service Test Office
100 PM EST Fri Jan 02 2026


   FCST     FCST
   Sat      Sun
   Jan 03   Jan 04

...TEST...
   Example
   Snow     MM
   -5/12    MM/40
   05/100   MM/00
";
        let lines = lines(text);
        assert!(parse_header(&lines).is_some());
        let mut issues = Vec::new();
        let bulletin = parse(text, &mut issues).expect("sft bulletin");
        assert!(issues.is_empty());
        let forecast = &bulletin.sections[0].stations[0].forecasts;
        assert_eq!(forecast[0].weather.as_deref(), Some("Snow"));
        assert_eq!(forecast[0].low, Some(-5));
        assert_eq!(forecast[0].high, Some(12));
        assert_eq!(forecast[0].precip_night_percent, Some(5));
        assert_eq!(forecast[0].precip_day_percent, Some(100));
        assert_eq!(forecast[1].weather, None);
        assert_eq!(forecast[1].low, None);
        assert_eq!(forecast[1].high, Some(40));
        assert_eq!(forecast[1].precip_night_percent, None);
        assert_eq!(forecast[1].precip_day_percent, Some(0));
    }

    #[test]
    fn reports_damaged_sft_station_and_recovers_next_station() {
        let text = "\
Tabular State Forecast for Test Area
National Weather Service Test Office
100 PM EST Fri Jan 02 2026


   FCST     FCST
   Sat      Sun
   Jan 03   Jan 04

...TEST...
   Broken
   Snow
   10/20
   00/00
   Good
   Rain     Sunny
   21/32    22/33
   10/20    30/40
";
        let mut issues = Vec::new();
        let bulletin = parse(text, &mut issues).expect("sft bulletin");
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "invalid_sft_station");
        let stations = &bulletin.sections[0].stations;
        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "Good");
        assert_eq!(stations[0].forecasts[1].high, Some(33));
    }

    #[test]
    fn routes_verified_sft_through_pipeline_and_keeps_generic_fallback() {
        let parsed = enrich_product("SFTPQ2.txt", SFTPQ2.as_bytes());
        assert_eq!(parsed.family, Some("sft_bulletin"));
        assert!(parsed.issues.is_empty());
        assert!(
            parsed
                .parsed
                .as_ref()
                .and_then(ProductArtifact::as_sft)
                .is_some()
        );

        let generic = enrich_product(
            "SFTXYZ.TXT",
            b"000 \nFPUS61 KBOX 022101\nSFTXYZ\nNarrative product without a table.\n",
        );
        assert_eq!(generic.family, Some("nws_text_product"));
        assert!(generic.parsed.is_none());
        assert!(generic.issues.is_empty());
    }

    // Literal Great Falls and test rows verify omitted operands and later-column rejection.
    #[test]
    fn daily_precipitation_preserves_alignment_and_recovers_after_missing_rows() {
        let input = "Tabular State Forecast for Oklahoma
Quantitative precipitation - inches - 12AM-12AM
FCST FCST FCST FCST FCST FCST FCST
Today Tue Wed Thu Fri Sat Sun
Dec 28 Dec 29 Dec 30 Dec 31 Jan 01 Jan 02 Jan 03
TULSA
Sunny Sunny Sunny Sunny Sunny Sunny Rain
/44 30/46 28/45 30/45 29/43 25/37 23/38
/00 00/00 00/00 00/00 00/10 10/20 30/10
0.00 MM 0.00 0.00 0.00 0.04 0.45";
        let mut issues = Vec::new();
        let bulletin = super::parse(input, &mut issues).unwrap();
        assert!(issues.is_empty());
        let forecasts = &bulletin.sections[0].stations[0].forecasts;
        assert_eq!(forecasts[0].precip_inches, Some(0.0));
        assert_eq!(forecasts[1].precip_inches, None);
        assert_eq!(forecasts[6].precip_inches, Some(0.45));
        let revised = input.replace(
            "Quantitative precipitation - inches",
            "Daily Precipitation - Inches",
        );
        assert_eq!(
            super::parse(&revised, &mut issues).unwrap().sections[0].stations[0].forecasts[6]
                .precip_inches,
            Some(0.45)
        );
        let damaged = input.replace("0.00 MM", "OTHER\nSunny Sunny Sunny Sunny Sunny Sunny Rain\n/44 30/46 28/45 30/45 29/43 25/37 23/38\n/00 00/00 00/00 00/00 00/10 10/20 30/10\n0.00 MM");
        let recovered = super::parse(&damaged, &mut issues).unwrap();
        assert_eq!(issues[0].code, "missing_sft_precipitation");
        assert_eq!(
            recovered.sections[0].stations[1].forecasts[6].precip_inches,
            Some(0.45)
        );
    }

    #[test]
    fn omitted_left_operand_requires_first_today_column() {
        // First Today column carries omitted low and night probability operands.
        let today = "\
Tabular State Forecast for North Central and Southwest Montana
National Weather Service Great Falls MT
711 AM MST Mon Dec 28 2026


   FCST     FCST     FCST     FCST     FCST     FCST     FCST
   Today    Tue      Wed      Thu      Fri      Sat      Sun
   Dec 28   Dec 29   Dec 30   Dec 31   Jan 01   Jan 02   Jan 03

...CENTRAL MONTANA...
   Great Falls
   Ptcldy   Mocldy   Ptcldy   Ptcldy   Ptcldy   Mocldy   Ptcldy
     /44    30/46    28/45    30/45    29/43    25/37    23/38
      /00    00/00    00/00    00/00    00/10    10/20    30/10
";
        let mut issues = Vec::new();
        let bulletin = parse(today, &mut issues).expect("sft bulletin");
        assert!(issues.is_empty());
        let forecast = &bulletin.sections[0].stations[0].forecasts;
        assert_eq!(forecast[0].low, None);
        assert_eq!(forecast[0].high, Some(44));
        assert_eq!(forecast[0].precip_night_percent, None);
        assert_eq!(forecast[0].precip_day_percent, Some(0));
        assert_eq!(forecast[1].low, Some(30));
        assert_eq!(forecast[1].high, Some(46));
        assert_eq!(forecast[1].precip_night_percent, Some(0));
        assert_eq!(forecast[1].precip_day_percent, Some(0));

        // A later column with omitted operands is rejected and diagnosed.
        let later = "\
Tabular State Forecast for Test Area
National Weather Service Test Office
100 PM EST Fri Jan 02 2026

   FCST     FCST
   Today    Tue
   Dec 28   Dec 29

   Example
   RAIN     RAIN
     /45     /50
      /00     /20
";
        let mut later_issues = Vec::new();
        assert!(parse(later, &mut later_issues).is_none());
        assert_eq!(later_issues[0].code, "invalid_sft_station");

        // An omitted left operand needs a Today label in the first column.
        let not_today = "\
Tabular State Forecast for Test Area
National Weather Service Test Office
100 PM EST Fri Jan 02 2026

   FCST     FCST
   Sat      Sun
   Jan 03   Jan 04

   Example
   RAIN     RAIN
     /45    40/50
      /00    10/20
";
        let mut not_today_issues = Vec::new();
        assert!(parse(not_today, &mut not_today_issues).is_none());
        assert_eq!(not_today_issues[0].code, "invalid_sft_station");
    }

    // Literal Bay Area rows verify repeated exact header blocks and mismatched blocks.
    #[test]
    fn repeated_exact_heading_blocks_are_skipped_and_changed_ones_diagnosed() {
        let text = "\
Tabular State Forecast for San Francisco Bay Area
National Weather Service San Francisco Bay Area
501 AM PST Mon Dec 28 2026


   FCST     FCST     FCST     FCST     FCST     FCST     FCST
   Today    Tue      Wed      Thu      Fri      Sat      Sun
   Dec 28   Dec 29   Dec 30   Dec 31   Jan 01   Jan 02   Jan 03

...North Bay...

   FCST     FCST     FCST     FCST     FCST     FCST     FCST
   Today    Tue      Wed      Thu      Fri      Sat      Sun
   Dec 28   Dec 29   Dec 30   Dec 31   Jan 01   Jan 02   Jan 03

   Cloverdale
   RAIN     RAIN     RAIN     RAIN     RAIN     SUNNY    RAIN
     /52    43/53    47/53    45/52    43/51    38/54    42/53
      /100   90/100  100/100  100/100  100/90    30/20    70/100

...East Bay...

   FCST     FCST     FCST     FCST     FCST     FCST     FCST
   Today    Tue      Wed      Thu      Fri      Sat      Sun
   Dec 28   Dec 29   Dec 30   Dec 31   Jan 01   Jan 02   Jan 03

   Oakland
   RAIN     RAIN     RAIN     RAIN     RAIN     SUNNY    RAIN
     /58    45/58    50/59    48/59    44/55    42/57    43/58
      /100   80/100  100/100  100/100   90/90    50/20    50/90
";
        let mut issues = Vec::new();
        let bulletin = parse(text, &mut issues).expect("sft bulletin");
        assert!(issues.is_empty());
        assert_eq!(bulletin.sections.len(), 2);
        assert_eq!(bulletin.sections[0].name.as_deref(), Some("North Bay"));
        assert_eq!(bulletin.sections[0].stations.len(), 1);
        assert_eq!(bulletin.sections[0].stations[0].name, "Cloverdale");
        assert_eq!(bulletin.sections[0].stations[0].forecasts[0].high, Some(52));
        assert_eq!(bulletin.sections[1].name.as_deref(), Some("East Bay"));
        assert_eq!(bulletin.sections[1].stations.len(), 1);
        assert_eq!(bulletin.sections[1].stations[0].name, "Oakland");

        // A repeated block with changed days is not exact and keeps its diagnostic.
        let changed = "\
Tabular State Forecast for Test Area
National Weather Service Test Office
100 PM EST Fri Jan 02 2026

   FCST     FCST
   Today    Tue
   Dec 28   Dec 29

   First
   RAIN     RAIN
     /45    40/50
      /00    10/20

   FCST     FCST
   Today    Wed
   Dec 28   Dec 30

   Second
   RAIN     RAIN
     /45    40/50
      /00    10/20
";
        let mut changed_issues = Vec::new();
        let changed_bulletin = parse(changed, &mut changed_issues).expect("sft bulletin");
        assert_eq!(changed_issues.len(), 1);
        assert_eq!(changed_issues[0].code, "invalid_sft_station");
        assert_eq!(changed_bulletin.sections[0].stations.len(), 2);
    }

    // Literal Great Falls footer text follows the terminator and must not be diagnosed.
    #[test]
    fn stops_before_verified_great_falls_footer() {
        let text = "\
Tabular State Forecast for North Central and Southwest Montana
National Weather Service Great Falls MT
711 AM MST Mon Dec 28 2026

   FCST     FCST
   Today    Tue
   Dec 28   Dec 29

...CENTRAL MONTANA...
   Great Falls
   Ptcldy   Mocldy
     /44    30/46
      /00    00/00

$$

http://www.weather.gov/greatfalls
";
        let mut issues = Vec::new();
        let bulletin = parse(text, &mut issues).expect("sft bulletin");
        assert!(issues.is_empty());
        assert_eq!(bulletin.sections.len(), 1);
        assert_eq!(bulletin.sections[0].stations.len(), 1);
        assert_eq!(bulletin.sections[0].stations[0].name, "Great Falls");
        assert_eq!(bulletin.sections[0].stations[0].forecasts[0].high, Some(44));
    }

    #[test]
    fn malformed_sft_preserves_family_and_issues() {
        let malformed = enrich_product(
            "SFTXYZ.TXT",
            b"000 \nFPUS61 KBOX 022101\nSFTXYZ\nTabular State Forecast for Test Area\n\n   FCST     FCST\n   Sat      Sun\n   Jan 03   Jan 04\n\n...TEST...\n   Broken\n",
        );
        assert_eq!(malformed.family, Some("sft_bulletin"));
        assert!(malformed.parsed.is_none());
        assert_eq!(malformed.issues[0].code, "invalid_sft_station");

        let empty = enrich_product(
            "SFTXYZ.TXT",
            b"000 \nFPUS61 KBOX 022101\nSFTXYZ\nTabular State Forecast for Test Area\n\n   FCST     FCST\n   Sat      Sun\n   Jan 03   Jan 04\n",
        );
        assert_eq!(empty.family, Some("sft_bulletin"));
        assert!(empty.parsed.is_none());
        assert_eq!(empty.issues[0].code, "invalid_sft_bulletin");
    }
}
