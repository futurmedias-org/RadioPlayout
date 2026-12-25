//! Releves d'antenne : chaque format, a l'octet pres.

use radio_contracts::{AsRunExportFormat, AsRunReportLineDto, DateTime, json};
use radio_server_core::reporting::ReportService;

use crate::common::{assert_golden, golden};

#[test]
fn every_export_format_is_the_file_of_the_reference() {
    let expected = golden("reports.txt");
    let lines: Vec<AsRunReportLineDto> = json::WEB.from_str(expected[0].1.as_ref().unwrap()).unwrap();
    assert_eq!(lines.len(), 5);
    let from = DateTime::utc(2026, 7, 1, 0, 0, 0);
    let to = DateTime::utc(2026, 7, 2, 0, 0, 0);
    let got: Vec<_> = expected
        .iter()
        .map(|(key, value)| {
            let Some((what, format)) = key.split_once(' ') else {
                return (key.clone(), value.clone());
            };
            let (lines, station) = if what == "vide" { (&[][..], "R&B") } else { (&lines[..], "RADIO") };
            let format = AsRunExportFormat::from_value(format.parse().unwrap());
            let text = ReportService::render(lines, format, station, from, to, "Europe/Paris".parse().unwrap());
            (key.clone(), Some(text))
        })
        .collect();
    assert_golden(&expected, &got);
}
