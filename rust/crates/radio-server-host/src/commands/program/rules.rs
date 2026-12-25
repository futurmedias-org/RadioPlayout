//! `rules`, `category-rules`, `category-rule`.

use radio_contracts::text::{eq_ignore_case, upper};
use radio_contracts::{CategoryRuleDto, RotationRulesDto};

use super::Program;
use super::format::{number, or_dash};
use crate::error::{HostError, Result};

impl Program<'_> {
    /// Sans option : affiche ; sinon, change ce qui est donne.
    pub(super) async fn rules(&self) -> Result<()> {
        let options = self.cli.options;
        let mut r = self.scheduling.rules(self.station.id).await?;
        if !options.is_empty() {
            r = RotationRulesDto {
                artist_separation_min: options.int("artist", r.artist_separation_min),
                title_separation_min: options.int("title", r.title_separation_min),
                album_separation_min: options.int("album", r.album_separation_min),
                random_window_percent: options.int("window", r.random_window_percent),
                hour_tolerance_sec: options.int("tolerance", r.hour_tolerance_sec),
                no_consecutive_slow: options
                    .get("slow")
                    .map_or(r.no_consecutive_slow, |slow| !eq_ignore_case(slow, "off")),
                track_separation_min: options.int("track", r.track_separation_min),
                max_penalty: options.int("max-penalty", r.max_penalty),
                track_penalty: options.int("p-track", r.track_penalty),
                title_penalty: options.int("p-title", r.title_penalty),
                artist_penalty: options.int("p-artist", r.artist_penalty),
                album_penalty: options.int("p-album", r.album_penalty),
                energy_penalty: options.int("p-energy", r.energy_penalty),
                ..r
            };
            self.scheduling.save_rules(self.station.id, &r).await?;
        }
        let (track, title, artist, album, energy) = (
            r.track_penalty,
            r.title_penalty,
            r.artist_penalty,
            r.album_penalty,
            r.energy_penalty,
        );
        let penalties = format!("piste {track} / titre {title} / artiste {artist} / album {album} / energie {energy}");
        say!(
            "Separation piste {} min ; penalites {penalties} ; budget accepte (MaxPenalty) {}",
            r.track_separation_min,
            r.max_penalty
        );
        let slow = if r.no_consecutive_slow { "interdit" } else { "autorise" };
        say!(
            "Separation artiste {} min, titre {} min, album {} min ; deux lents de suite : {slow} (energie <= {}) ; fenetre de tirage {} % ; tolerance {} s",
            r.artist_separation_min,
            r.title_separation_min,
            r.album_separation_min,
            r.slow_energy_max,
            r.random_window_percent,
            r.hour_tolerance_sec
        );
        Ok(())
    }

    pub(super) async fn print_category_rules(&self) -> Result<()> {
        let categories = self.categories().await?;
        let rules = self.scheduling.category_rules(self.station.id).await?;
        if rules.is_empty() {
            say!("Aucune surcharge par categorie (les regles de la station s'appliquent partout).");
        }
        for r in rules {
            let known = categories.iter().find(|category| category.id == r.category_id);
            let code = known.map_or_else(|| format!("#{}", r.category_id), |category| category.code.clone());
            let (title, artist) = (or_dash(r.title_separation_min), or_dash(r.artist_separation_min));
            let (track, album) = (or_dash(r.track_separation_min), or_dash(r.album_separation_min));
            let (hourly, budget) = (or_dash(r.max_per_hour), or_dash(r.max_penalty));
            say!(
                "{code:<14} titre {title:>4}  artiste {artist:>4}  piste {track:>4}  album {album:>4}  max/h {hourly:>3}  budget {budget:>4}"
            );
        }
        Ok(())
    }

    /// `N`, ou `none` pour la regle de la station ; `--clear` retire la surcharge.
    pub(super) async fn set_category_rule(&self, code: &str) -> Result<()> {
        let options = self.cli.options;
        let categories = self.categories().await?;
        let category = categories.iter().find(|category| category.code == upper(code));
        let category = category.ok_or_else(|| HostError::argument(format!("Categorie inconnue : {code}")))?;
        let none = CategoryRuleDto {
            category_id: category.id,
            ..Default::default()
        };
        let rules = self.scheduling.category_rules(self.station.id).await?;
        let current = rules
            .into_iter()
            .find(|rule| rule.category_id == category.id)
            .unwrap_or_else(|| none.clone());
        let value = |key: &str, current: Option<i32>| match options.get(key) {
            None => Ok(current),
            Some(text) if eq_ignore_case(text, "none") => Ok(None),
            Some(text) => number(text).map(Some),
        };
        let next = if options.has("clear") {
            none
        } else {
            CategoryRuleDto {
                title_separation_min: value("title", current.title_separation_min)?,
                artist_separation_min: value("artist", current.artist_separation_min)?,
                track_separation_min: value("track", current.track_separation_min)?,
                album_separation_min: value("album", current.album_separation_min)?,
                max_per_hour: value("max-per-hour", current.max_per_hour)?,
                max_penalty: value("max-penalty", current.max_penalty)?,
                ..current
            }
        };
        self.scheduling.save_category_rule(&next).await?;
        let result = if next.is_empty() {
            "surcharge retiree".to_owned()
        } else {
            let (title, artist) = (or_dash(next.title_separation_min), or_dash(next.artist_separation_min));
            let (track, album) = (or_dash(next.track_separation_min), or_dash(next.album_separation_min));
            let (hourly, budget) = (or_dash(next.max_per_hour), or_dash(next.max_penalty));
            format!("titre {title} / artiste {artist} / piste {track} / album {album} min, max/h {hourly}, budget {budget}")
        };
        tracing::info!("Categorie {} : {result}", category.code);
        Ok(())
    }
}
