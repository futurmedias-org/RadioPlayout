//! Fichiers `radio-server-AAAAMMJJ.log` : un par jour, les 30 derniers gardes.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::{Local, NaiveDate};

const PREFIX: &str = "radio-server-";
const SUFFIX: &str = ".log";
const KEPT: usize = 30;

pub struct DailyFiles {
    directory: PathBuf,
    current: Option<(NaiveDate, File)>,
}

impl DailyFiles {
    pub fn open(directory: PathBuf) -> io::Result<Self> {
        std::fs::create_dir_all(&directory)?;
        let mut files = DailyFiles { directory, current: None };
        files.roll(Local::now().date_naive());
        Ok(files)
    }

    /// Le fichier manque (disque plein, dossier efface) : il est rouvert a la ligne suivante.
    pub fn write(&mut self, day: NaiveDate, text: &str) {
        if self.current.as_ref().is_none_or(|(open, _)| *open != day) {
            self.roll(day);
        }
        if let Some((_, file)) = &mut self.current
            && file.write_all(text.as_bytes()).is_err()
        {
            self.current = None;
        }
    }

    fn roll(&mut self, day: NaiveDate) {
        let path = self.directory.join(format!("{PREFIX}{}{SUFFIX}", day.format("%Y%m%d")));
        self.current = OpenOptions::new().create(true).append(true).open(path).ok().map(|file| (day, file));
        purge(&self.directory);
    }
}

fn purge(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else { return };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| is_daily(name))
        .collect();
    names.sort_unstable();
    for old in names.iter().rev().skip(KEPT) {
        _ = std::fs::remove_file(directory.join(old));
    }
}

fn is_daily(name: &str) -> bool {
    let day = name.strip_prefix(PREFIX).and_then(|rest| rest.strip_suffix(SUFFIX));
    day.is_some_and(|day| day.len() == 8 && day.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garde_les_trente_derniers_jours_et_les_autres_fichiers() {
        let directory = std::env::temp_dir().join(format!("journal-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let first = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        std::fs::write(directory.join("radio-server-notes.log"), "").unwrap();
        let mut files = DailyFiles {
            directory: directory.clone(),
            current: None,
        };
        for day in first.iter_days().take(35) {
            files.write(day, "ligne\n");
        }
        let mut names: Vec<_> = std::fs::read_dir(&directory)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort_unstable();
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(names.len(), 31);
        assert_eq!(names[0], "radio-server-20260106.log");
        assert_eq!(names[30], "radio-server-notes.log");
    }
}
