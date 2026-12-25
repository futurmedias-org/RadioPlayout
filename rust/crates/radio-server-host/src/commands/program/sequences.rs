//! `sequences`, `sequence set`, `sequence import`.

use radio_contracts::text::{eq_ignore_case, parse_int, upper};
use radio_contracts::{MusicTemplateDto, MusicTemplateSlotDto, PickSourceDto};
use radio_server_data::{Category, params};

use super::Program;
use super::format::{import_lines, parts, pick_source};
use crate::error::{HostError, Result};

/// Blocs que `sequence set` sait ecrire.
const BLOCKS: i32 = 16;

impl Program<'_> {
    pub(super) async fn print_sequences(&self, word: &str) -> Result<()> {
        for t in self.scheduling.templates(self.station.id).await? {
            say!("{:>3}  {word}{:<12} {}", t.id, t.code, t.name);
            for block in blocks(&t.slots) {
                let slots = t.slots.iter().filter(|slot| slot.block == block);
                let names: Vec<_> = slots
                    .map(|slot| slot.label.clone().unwrap_or_else(|| pick_source(&slot.source)))
                    .collect();
                say!("      bloc {block} : {}", names.join(" > "));
            }
        }
        Ok(())
    }

    /// `--b1 SUPERHIT,JC,HIT --b2 ...` : codes de categories.
    pub(super) async fn set_sequence(&self, code: &str) -> Result<()> {
        let options = self.cli.options;
        let categories = self.categories().await?;
        let mut slots = Vec::new();
        for block in 1..=BLOCKS {
            for wanted in options.get(&format!("b{block}")).into_iter().flat_map(parts) {
                let category = by_code(&categories, wanted);
                let category = category.ok_or_else(|| HostError::argument(format!("Categorie inconnue : {wanted} (bloc {block})")))?;
                slots.push(slot(slots.len(), category, block));
            }
        }
        if slots.is_empty() {
            return Err(HostError::argument("Aucun creneau : donner au moins --b1 CODE,CODE"));
        }
        let existing = self
            .scheduling
            .templates(self.station.id)
            .await?
            .into_iter()
            .find(|t| eq_ignore_case(&t.code, code));
        let existing = existing.unwrap_or_else(|| MusicTemplateDto {
            name: code.to_owned(),
            ..Default::default()
        });
        let saved = MusicTemplateDto {
            id: existing.id,
            station_id: self.station.id,
            code: upper(code),
            name: options.owned("name").unwrap_or(existing.name),
            notes: options.owned("notes").or(existing.notes),
            slots,
            ..Default::default()
        };
        let saved = self.scheduling.save_template(&saved).await?;
        tracing::info!(
            "Sequence {} (#{}) : {} bloc(s), {} creneau(x)",
            saved.code,
            saved.id,
            blocks(&saved.slots).len(),
            saved.slots.len()
        );
        Ok(())
    }

    /// Une ligne par bloc : « CODE;Nom;bloc;CAT1,CAT2,... » (migration mAirList).
    pub(super) async fn import_sequences(&self, file: &str) -> Result<()> {
        let categories = self.categories().await?;
        let mut sequences: Vec<MusicTemplateDto> = Vec::new();
        let mut unknown: Vec<String> = Vec::new();
        for (number, line) in import_lines(file)? {
            let fields: Vec<&str> = line.split(';').map(str::trim).collect();
            let block = fields.get(2).and_then(|block| parse_int(block)).filter(|block| *block >= 1);
            let (&[code, name, _, wanted, ..], Some(block)) = (&fields[..], block) else {
                return Err(HostError::argument(format!(
                    "Ligne {number} : attendu « CODE;Nom;bloc;CAT1,CAT2,... »"
                )));
            };
            let code = upper(code);
            let index = sequences
                .iter()
                .position(|known| eq_ignore_case(&known.code, &code))
                .unwrap_or_else(|| {
                    let name = if name.is_empty() { code.clone() } else { name.to_owned() };
                    sequences.push(MusicTemplateDto {
                        station_id: self.station.id,
                        code,
                        name,
                        ..Default::default()
                    });
                    sequences.len() - 1
                });
            let slots = &mut sequences[index].slots;
            for wanted in parts(wanted) {
                match by_code(&categories, wanted) {
                    Some(category) => slots.push(slot(slots.len(), category, block)),
                    None if unknown.iter().any(|known| eq_ignore_case(known, wanted)) => {}
                    None => unknown.push(wanted.to_owned()),
                }
            }
        }
        if !unknown.is_empty() {
            unknown.sort_by_cached_key(|code| upper(code));
            let unknown = unknown.join(", ");
            return Err(HostError::argument(format!(
                "Categories inconnues (creer d'abord avec « category add ») : {unknown}"
            )));
        }
        if sequences.is_empty() {
            return Err(HostError::argument("Aucune sequence dans le fichier"));
        }
        let known = self.scheduling.templates(self.station.id).await?;
        for mut sequence in sequences {
            if sequence.slots.is_empty() {
                tracing::warn!("Sequence {} ignoree : aucun creneau", sequence.code);
                continue;
            }
            let existing = known.iter().find(|t| eq_ignore_case(&t.code, &sequence.code));
            sequence.id = existing.map_or(0, |t| t.id);
            sequence.notes = existing
                .and_then(|t| t.notes.clone())
                .or_else(|| Some("Import mAirList".to_owned()));
            let saved = self.scheduling.save_template(&sequence).await?;
            let verb = if existing.is_none() { "creee" } else { "remplacee" };
            let (blocks, slots) = (blocks(&saved.slots).len(), saved.slots.len());
            tracing::info!(
                "Sequence {} (#{}) {verb} : {blocks} bloc(s), {slots} creneau(x)",
                saved.code,
                saved.id
            );
        }
        Ok(())
    }

    pub(super) async fn categories(&self) -> Result<Vec<Category>> {
        let mut db = self.cli.db()?.context();
        Ok(db
            .query::<Category>()
            .filter("`StationId` = ?", params![self.station.id])
            .to_list()
            .await?)
    }
}

fn by_code<'a>(categories: &'a [Category], code: &str) -> Option<&'a Category> {
    categories.iter().find(|category| eq_ignore_case(&category.code, code))
}

fn slot(position: usize, category: &Category, block: i32) -> MusicTemplateSlotDto {
    MusicTemplateSlotDto {
        position: i32::try_from(position).unwrap_or(i32::MAX),
        label: Some(category.code.clone()),
        source: PickSourceDto {
            category_id: Some(category.id),
            ..Default::default()
        },
        block,
        ..Default::default()
    }
}

/// Numeros des blocs, dans l'ordre.
fn blocks(slots: &[MusicTemplateSlotDto]) -> Vec<i32> {
    let mut blocks: Vec<i32> = slots.iter().map(|slot| slot.block).collect();
    blocks.sort_unstable();
    blocks.dedup();
    blocks
}
