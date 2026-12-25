use std::rc::Rc;

use radio_ui::{bindable, model::Observable};

use crate::{
    shortcuts::shortcut_catalog,
    view_models::{day_name, time_text},
};

/// Une case jour × heure × ecran : les passages de la campagne editee, et ce que les autres campagnes de la meme periode y ont reserve.
#[derive(Debug)]
pub struct CampaignCellViewModel {
    pub day_of_week: i32,
    pub hour: i32,
    pub list_id: i32,
    list_name: String,
    /// Passages de cette campagne.
    pub count: Observable<i32>,
    /// Spots des autres campagnes.
    pub others: Observable<i32>,
    /// Temps d'antenne de tous les spots de la case, cette campagne comprise.
    pub fill_ms: Observable<i64>,
    /// Duree cible de l'ecran.
    pub target_ms: Observable<Option<i32>>,
}

bindable!(CampaignCellViewModel {
    day_of_week,
    hour,
    count,
    others,
    fn is_booked,
    fn text,
    fn others_text,
    fn is_overfull,
    fn tooltip
});

impl CampaignCellViewModel {
    pub(super) fn new(day_of_week: i32, hour: i32, list_id: i32, list_name: &str) -> Rc<Self> {
        Rc::new(Self {
            day_of_week,
            hour,
            list_id,
            list_name: list_name.to_owned(),
            count: Observable::default(),
            others: Observable::default(),
            fill_ms: Observable::default(),
            target_ms: Observable::default(),
        })
    }

    pub fn is_booked(&self) -> bool {
        self.count.get() > 0
    }

    pub fn text(&self) -> String {
        match self.count.get() {
            0 => String::new(),
            1 => "●".to_owned(),
            count => format!("×{count}"),
        }
    }

    pub fn others_text(&self) -> String {
        match self.others.get() {
            0 => String::new(),
            others => format!("+{others}"),
        }
    }

    fn target(&self) -> Option<i64> {
        self.target_ms.get().filter(|target| *target > 0).map(i64::from)
    }

    /// Le remplissage depasse la duree cible de l'ecran : contour ambre.
    pub fn is_overfull(&self) -> bool {
        self.target().is_some_and(|target| self.fill_ms.get() > target)
    }

    /// « lundi 08h · Écran pub H15 : 3 spots · 1:25 sur 1:35 (dont 1 de cette campagne) », puis les gestes.
    pub fn tooltip(&self) -> String {
        let (count, others) = (self.count.get(), self.others.get());
        let mut text = format!("{} {:02}h", day_name(self.day_of_week).to_lowercase(), self.hour);
        if !self.list_name.is_empty() {
            text += &format!(" · {}", self.list_name);
        }
        text += " : ";
        match count + others {
            0 => text += "vide",
            spots => {
                let s = if spots > 1 { "s" } else { "" };
                text += &format!("{spots} spot{s} · {}", time_text::duration_ms(self.fill_ms.get()));
                if let Some(target) = self.target() {
                    text += &format!(" sur {}", time_text::duration_ms(target));
                }
            }
        }
        if count > 0 && others > 0 {
            text += &format!(" (dont {count} de cette campagne)");
        } else if count > 0 {
            text += " (cette campagne)";
        }
        if self.is_overfull() {
            text += " — dépasse la durée de l'écran";
        }
        let click = if count == 0 { "réserver" } else { "libérer" };
        let more = shortcut_catalog::display("Maj+clic");
        format!("{text}\nclic = {click}, {more} = un passage de plus")
    }
}

/// Une heure : les cases des sept jours, chaque jour decoupe en ecrans.
#[derive(Debug)]
pub struct CampaignRowViewModel {
    pub hour: i32,
    pub cells: Vec<Rc<CampaignCellViewModel>>,
}

bindable!(CampaignRowViewModel { hour, cells, fn label });

impl CampaignRowViewModel {
    pub fn label(&self) -> String {
        format!("{:02}h", self.hour)
    }
}

/// Une colonne jour × ecran : son en-tete reserve ou libere toute la colonne.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CampaignColumnViewModel {
    pub day_of_week: i32,
    pub list_id: i32,
    pub label: String,
    pub list_name: String,
}

bindable!(record CampaignColumnViewModel { day_of_week, list_id, label, list_name, fn tooltip });

impl CampaignColumnViewModel {
    pub fn tooltip(&self) -> String {
        format!(
            "{} · {} : réserver ou libérer toute la colonne",
            day_name(self.day_of_week).to_lowercase(),
            self.list_name
        )
    }
}

/// Un spot de la mediatheque proposable a une campagne.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpotChoice {
    pub id: i64,
    pub title: String,
    pub duration_ms: i32,
}

bindable!(record SpotChoice { id, title, duration_ms, fn duration_text, fn label });

impl SpotChoice {
    pub fn duration_text(&self) -> String {
        time_text::duration_ms(self.duration_ms.into())
    }

    /// « Spot Garage Martin (0:20) ».
    pub fn label(&self) -> String {
        format!("{} ({})", self.title, self.duration_text())
    }
}
