//! Porte de `Metrics/PrometheusExposition.cs`.

use std::collections::HashSet;
use std::fmt::Write;

use radio_contracts::json;

/// Exposition au format texte de Prometheus (version 0.0.4) : les echantillons d'une famille sortent groupes, derriere un seul # HELP et un seul # TYPE, quel que
/// soit l'ordre d'ajout ; une serie deja vue est ignoree, une exposition invalide ferait perdre tout le releve. Noms de metriques et d'etiquettes : des constantes
/// du code, jamais des donnees.
#[derive(Default)]
pub struct PrometheusExposition(Vec<Family>);

struct Family {
    name: &'static str,
    kind: &'static str,
    help: &'static str,
    samples: Vec<String>,
    seen: HashSet<String>,
}

impl PrometheusExposition {
    pub const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

    pub fn gauge(&mut self, name: &'static str, help: &'static str, value: f64, labels: &[(&'static str, &str)]) {
        self.add(name, "gauge", help, value, labels);
    }

    pub fn counter(&mut self, name: &'static str, help: &'static str, value: f64, labels: &[(&'static str, &str)]) {
        self.add(name, "counter", help, value, labels);
    }

    fn add(&mut self, name: &'static str, kind: &'static str, help: &'static str, value: f64, labels: &[(&'static str, &str)]) {
        let known = self.0.iter().position(|f| f.name == name);
        let known = known.unwrap_or_else(|| {
            self.0.push(Family {
                name,
                kind,
                help,
                samples: Vec::new(),
                seen: HashSet::new(),
            });
            self.0.len() - 1
        });
        let family = &mut self.0[known];
        let labels: Vec<String> = labels.iter().map(|(n, v)| format!("{n}=\"{}\"", escape_label_value(v))).collect();
        let series = if labels.is_empty() {
            String::new()
        } else {
            format!("{{{}}}", labels.join(","))
        };
        if family.seen.insert(series.clone()) {
            family.samples.push(format!("{name}{series} {}", format_value(value)));
        }
    }

    pub fn render(&self) -> String {
        let mut out = String::with_capacity(8 * 1024);
        for f in &self.0 {
            let _ = write!(out, "# HELP {} {}\n# TYPE {} {}\n", f.name, escape_help(f.help), f.name, f.kind);
            for sample in &f.samples {
                out.push_str(sample);
                out.push('\n');
            }
        }
        out
    }
}

/// Seuls la barre oblique inverse, le guillemet et le saut de ligne s'echappent ; un retour chariot n'a pas d'echappement valide.
fn escape_label_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', " ")
}

fn escape_help(help: &str) -> String {
    help.replace('\\', "\\\\").replace('\n', "\\n")
}

fn format_value(value: f64) -> String {
    if value.is_nan() {
        "NaN".into()
    } else if value.is_infinite() {
        if value > 0.0 { "+Inf" } else { "-Inf" }.into()
    } else {
        // Le nombre le plus court qui redonne la meme valeur, ecrit comme en JSON.
        json::DEFAULT.to_string(&value).expect("nombre fini")
    }
}
