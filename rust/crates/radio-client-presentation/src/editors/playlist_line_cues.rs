use std::{cell::RefCell, fmt, rc::Rc, sync::Arc};

use radio_client_core::{Error, Result, cue_store::CueStore};
use radio_contracts::{CuePointsDto, ManualCuesDto, MediaCueDto, cue_rules};
use radio_ui::model::Observable;

use crate::{
    abstractions::background,
    view_models::{MainViewModel, PlaylistItemViewModel},
};

/// Reperes d'une ligne de la playlist (Ctrl+E depuis l'Antenne) : l'onde, la duree et les marqueurs automatiques viennent de l'element ; les marqueurs affiches
/// sont ceux que la ligne joue. Enregistrer ecrit la ligne seule, par la commande d'antenne ; la fiche de la mediatheque n'est ecrite que si `also_library`.
pub struct PlaylistLineCues {
    main: Rc<MainViewModel>,
    pub line: Rc<PlaylistItemViewModel>,
    /// Marqueurs de l'element d'une ligne (cle : son media, sinon la ligne).
    line_media: Arc<dyn CueStore>,
    /// Marqueurs de la mediatheque (cle : le media).
    library: Arc<dyn CueStore>,
    media: RefCell<Option<MediaCueDto>>,
    /// « Enregistrer aussi dans la médiathèque » : la fiche ne change que sur demande.
    pub also_library: Observable<bool>,
}

impl fmt::Debug for PlaylistLineCues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PlaylistLineCues({})", self.line.id)
    }
}

async fn read(store: &Arc<dyn CueStore>, id: i64) -> Result<Option<MediaCueDto>> {
    let store = store.clone();
    background(async move { store.get(id).await }).await
}

impl PlaylistLineCues {
    pub fn new(
        main: Rc<MainViewModel>,
        line: Rc<PlaylistItemViewModel>,
        line_media: Arc<dyn CueStore>,
        library: Arc<dyn CueStore>,
    ) -> Rc<Self> {
        Rc::new(Self {
            main,
            line,
            line_media,
            library,
            media: RefCell::default(),
            also_library: Observable::default(),
        })
    }

    /// La ligne vient d'un element de la mediatheque : ses reperes peuvent aussi y etre enregistres.
    pub fn can_save_to_library(&self) -> bool {
        self.line.media_item_id.is_some()
    }

    fn played(&self, media: &MediaCueDto) -> CuePointsDto {
        self.line.cues.borrow().clone().unwrap_or_else(|| media.effective.clone())
    }

    pub async fn get(&self) -> Result<Option<MediaCueDto>> {
        let line = &self.line;
        // Par son media d'abord ; une ligne de la demonstration sans media, par son identifiant.
        let mut media = match line.media_item_id {
            Some(id) => read(&self.library, id).await?,
            None => None,
        };
        if media.is_none() {
            media = read(&self.line_media, line.media_item_id.unwrap_or(line.id)).await?;
        }
        let Some(media) = media else { return Ok(None) };
        let seen = self.for_line(&media, self.played(&media));
        self.media.replace(Some(media));
        Ok(Some(seen))
    }

    /// La ligne seule recoit toujours « aucun » (ses reperes sont des valeurs), mais la case de la mediatheque peut se cocher apres coup : on suit la
    /// mediatheque, pour ne jamais ecrire dans la fiche un « aucun » que le serveur ignorerait.
    pub fn none_unavailable_reason(&self) -> Option<&'static str> {
        self.can_save_to_library().then(|| self.library.none_unavailable_reason()).flatten()
    }

    pub async fn save(&self, manual: ManualCuesDto) -> Result<MediaCueDto> {
        if self.media.borrow().is_none() {
            self.get().await?;
        }
        let media = self.media.borrow().clone();
        let media = media.ok_or_else(|| Error::InvalidOperation("élément de la ligne introuvable".to_owned()))?;
        let effective = line_effective(&media, &manual, &self.played(&media));
        let errors = cue_rules::validate(&effective, media.duration_ms);
        if !errors.is_empty() {
            return Err(Error::InvalidArgument(errors.join(" ")));
        }
        // La ligne d'abord : un refus (ligne partie, droit manquant) n'ecrit rien dans la mediatheque.
        if let Some(refusal) = self.main.apply_line_cues(self.line.id, effective.clone(), "Repères").await {
            return Err(Error::InvalidOperation(refusal));
        }
        if self.also_library.get()
            && let Some(id) = self.line.media_item_id
        {
            let (library, sent) = (self.library.clone(), manual.clone());
            let saved = background(async move { library.save(id, &sent).await })
                .await
                .map_err(|error| Error::InvalidOperation(format!("repères appliqués à la ligne, mais pas à la médiathèque : {error}")))?;
            self.media.replace(Some(saved));
            self.main
                .last_info
                .set("Repères appliqués à la playlist et enregistrés dans la médiathèque");
        }
        let mut seen = self.for_line(&media, effective);
        seen.manual = manual;
        Ok(seen)
    }

    /// L'element vu par la ligne : ses marqueurs effectifs ; manuel = ce qui differe de l'element, en plus de ses propres surcharges.
    fn for_line(&self, media: &MediaCueDto, line: CuePointsDto) -> MediaCueDto {
        fn pick(line: Option<i32>, media: Option<i32>, manual: Option<i32>) -> Option<i32> {
            if line == media { manual } else { line }
        }
        // « Aucun » vient de la fiche seule : une ligne a qui il manque un marqueur que la fiche donne s'affiche « non posé », jamais « supprimé ».
        fn none(line: Option<i32>, media: Option<bool>) -> Option<bool> {
            media.map(|is_none| is_none && line.is_none())
        }
        let (e, m) = (&media.effective, &media.manual);
        let manual = ManualCuesDto {
            cue_in_ms: pick(Some(line.cue_in_ms), Some(e.cue_in_ms), m.cue_in_ms),
            cue_out_ms: pick(line.cue_out_ms, e.cue_out_ms, m.cue_out_ms),
            intro_end_ms: pick(line.intro_end_ms, e.intro_end_ms, m.intro_end_ms),
            outro_start_ms: pick(line.outro_start_ms, e.outro_start_ms, m.outro_start_ms),
            segue_ms: pick(line.segue_ms, e.segue_ms, m.segue_ms),
            fade_in_ms: pick(line.fade_in_ms, e.fade_in_ms, m.fade_in_ms),
            fade_out_ms: pick(line.fade_out_ms, e.fade_out_ms, m.fade_out_ms),
            gain_override_db: if (line.gain_db - e.gain_db).abs() > 0.001 {
                Some(f64::from(line.gain_db))
            } else {
                m.gain_override_db
            },
            intro2_ms: pick(line.intro2_ms, e.intro2_ms, m.intro2_ms),
            intro3_ms: pick(line.intro3_ms, e.intro3_ms, m.intro3_ms),
            hook_in_ms: pick(line.hook_in_ms, e.hook_in_ms, m.hook_in_ms),
            hook_fade_ms: pick(line.hook_fade_ms, e.hook_fade_ms, m.hook_fade_ms),
            hook_out_ms: pick(line.hook_out_ms, e.hook_out_ms, m.hook_out_ms),
            loop_in_ms: pick(line.loop_in_ms, e.loop_in_ms, m.loop_in_ms),
            loop_out_ms: pick(line.loop_out_ms, e.loop_out_ms, m.loop_out_ms),
            anchor_ms: pick(line.anchor_ms, e.anchor_ms, m.anchor_ms),
            no_intro: none(line.intro_end_ms, m.no_intro),
            no_outro: none(line.outro_start_ms, m.no_outro),
            no_segue: none(line.segue_ms, m.no_segue),
        };
        MediaCueDto {
            media_item_id: self.line.id,
            manual,
            effective: line,
            ..media.clone()
        }
    }
}

/// Reperes a envoyer a la ligne : la regle d'effectivite, sauf pour la fin d'intro, l'outro et l'enchainement que l'operateur n'a pas touches : la ligne garde
/// les siens. Sans cela, une ligne sans enchainement le recevait de l'analyse des qu'on retouchait son debut.
fn line_effective(media: &MediaCueDto, manual: &ManualCuesDto, line: &CuePointsDto) -> CuePointsDto {
    let mut effective = cue_rules::effective(&media.auto, manual, media.duration_ms);
    if manual.intro_end_ms.is_none() && manual.no_intro.is_none() {
        effective.intro_end_ms = line.intro_end_ms;
    }
    if manual.outro_start_ms.is_none() && manual.no_outro.is_none() {
        effective.outro_start_ms = line.outro_start_ms;
    }
    if manual.segue_ms.is_none() && manual.no_segue.is_none() {
        effective.segue_ms = line.segue_ms;
    }
    effective
}
