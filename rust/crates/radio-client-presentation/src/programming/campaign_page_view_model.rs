use std::{
    fmt,
    rc::{Rc, Weak},
};

use chrono::{Datelike, NaiveDate};
use radio_contracts::AdCampaignDto;
use radio_ui::{
    bindable, bindable_enum,
    model::{Command, Observable, ObservableList},
};

use crate::{
    text_order::TextKey,
    view_models::{CampaignEditorViewModel, period_text},
};

bindable_enum! {
    /// Ou en est une campagne aujourd'hui, dans l'ordre de la liste.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub enum CampaignStatus {
        Running,
        Upcoming,
        Suspended,
        Ended,
    }
}

impl CampaignStatus {
    fn of(campaign: &AdCampaignDto, today: NaiveDate) -> Self {
        if !campaign.is_active {
            Self::Suspended
        } else if campaign.end_date < today {
            Self::Ended
        } else if campaign.start_date > today {
            Self::Upcoming
        } else {
            Self::Running
        }
    }

    fn group(self) -> &'static str {
        match self {
            Self::Running => "EN COURS",
            Self::Upcoming => "À VENIR",
            Self::Suspended => "SUSPENDUES",
            Self::Ended => "TERMINÉES",
        }
    }
}

/// Une campagne de la liste, avec son etat ecrit.
#[derive(Debug)]
pub struct CampaignListItem {
    pub dto: Rc<AdCampaignDto>,
    pub status: CampaignStatus,
    /// « encore 5 jours », « commence demain »…
    pub when_text: String,
    /// Premiere de son groupe : l'en-tete s'ecrit au-dessus.
    pub is_group_start: bool,
    pub group_title: String,
    pub is_selected: Observable<bool>,
}

bindable!(CampaignListItem {
    fn name,
    fn advertiser,
    fn has_advertiser,
    status,
    fn status_label,
    fn status_tone,
    fn period_text,
    when_text,
    fn bookings_text,
    is_group_start,
    group_title,
    is_selected
});

impl CampaignListItem {
    pub fn name(&self) -> &str {
        &self.dto.name
    }

    pub fn advertiser(&self) -> &str {
        self.dto.advertiser.as_deref().unwrap_or_default()
    }

    pub fn has_advertiser(&self) -> bool {
        !self.advertiser().is_empty()
    }

    pub fn status_label(&self) -> &'static str {
        match self.status {
            CampaignStatus::Running => "EN COURS",
            CampaignStatus::Upcoming => "À VENIR",
            CampaignStatus::Ended => "TERMINÉE",
            CampaignStatus::Suspended => "SUSPENDUE",
        }
    }

    pub fn status_tone(&self) -> &'static str {
        match self.status {
            CampaignStatus::Running => "ready",
            CampaignStatus::Upcoming => "cue",
            CampaignStatus::Ended => "neutral",
            CampaignStatus::Suspended => "warning",
        }
    }

    pub fn period_text(&self) -> String {
        period_text(self.dto.start_date, self.dto.end_date)
    }

    pub fn bookings_text(&self) -> String {
        match self.dto.weekly_bookings() {
            0 => "aucun passage".to_owned(),
            1 => "1 passage/sem.".to_owned(),
            count => format!("{count} passages/sem."),
        }
    }
}

fn when_text(campaign: &AdCampaignDto, status: CampaignStatus, today: NaiveDate) -> String {
    match status {
        CampaignStatus::Running => match (campaign.end_date - today).num_days() {
            0 => "se termine ce soir".to_owned(),
            1 => "se termine demain".to_owned(),
            days => format!("encore {days} jours"),
        },
        CampaignStatus::Upcoming => match (campaign.start_date - today).num_days() {
            1 => "commence demain".to_owned(),
            days => format!("commence dans {days} jours"),
        },
        CampaignStatus::Ended => format!("terminée le {}", campaign.end_date.format("%d/%m")),
        CampaignStatus::Suspended => "suspendue : aucun passage".to_owned(),
    }
}

/// Onglet CAMPAGNES : l'editeur, et sa liste rangee par etat : en cours, a venir, suspendues, terminees.
pub struct CampaignPageViewModel {
    pub campaign: Rc<CampaignEditorViewModel>,
    today: Box<dyn Fn() -> NaiveDate>,
    pub items: ObservableList<Rc<CampaignListItem>>,
    item: Observable<Option<Rc<CampaignListItem>>>,
    /// Le rapport de diffusion est affiche.
    pub show_report: Observable<bool>,
    pub close_report_command: Command,
}

bindable!(CampaignPageViewModel {
    campaign,
    items,
    fn selected_item = set_selected_item,
    fn has_campaigns,
    fn count_text,
    show_report,
    close_report_command
});

impl fmt::Debug for CampaignPageViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CampaignPageViewModel({})", self.count_text())
    }
}

impl CampaignPageViewModel {
    /// `today` : le jour de la station.
    pub fn new(campaign: Rc<CampaignEditorViewModel>, today: impl Fn() -> NaiveDate + 'static) -> Rc<Self> {
        let page = Rc::new_cyclic(|this: &Weak<Self>| Self {
            campaign,
            today: Box::new(today),
            items: ObservableList::new(),
            item: Observable::default(),
            show_report: Observable::default(),
            close_report_command: Command::new(this, |page: &Self| {
                page.show_report.set(false);
            }),
        });
        let (this, campaign) = (Rc::downgrade(&page), &page.campaign);
        campaign.listed.on(&this, |page, ()| page.rebuild());
        campaign.edited.on(&this, |page, ()| page.sync_selection());
        campaign.reported.on(&this, |page, ()| {
            page.show_report.set(true);
        });
        campaign.report_text.changed(&this, |page, text| {
            if text.is_empty() {
                page.show_report.set(false);
            }
        });
        page.rebuild();
        page
    }

    pub fn has_campaigns(&self) -> bool {
        !self.items.is_empty()
    }

    /// « 2 en cours · 1 à venir · 3 terminées ».
    pub fn count_text(&self) -> String {
        let count = |status| self.items.with(|items| items.iter().filter(|item| item.status == status).count());
        let named = |status, one: &str, many: &str| match count(status) {
            0 => None,
            1 => Some(format!("1 {one}")),
            count => Some(format!("{count} {many}")),
        };
        let parts: Vec<_> = [
            named(CampaignStatus::Running, "en cours", "en cours"),
            named(CampaignStatus::Upcoming, "à venir", "à venir"),
            named(CampaignStatus::Ended, "terminée", "terminées"),
            named(CampaignStatus::Suspended, "suspendue", "suspendues"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            "aucune campagne".to_owned()
        } else {
            parts.join(" · ")
        }
    }

    fn rebuild(&self) {
        let today = (self.today)();
        let mut campaigns = self.campaign.campaigns.to_vec();
        campaigns.sort_by_cached_key(|campaign| {
            let status = CampaignStatus::of(campaign, today);
            let end = campaign.end_date.num_days_from_ce();
            let end = if status == CampaignStatus::Ended { -end } else { end };
            (status, end, TextKey::new(&campaign.name.to_lowercase()))
        });
        let mut items = Vec::with_capacity(campaigns.len());
        for status in CampaignStatus::ALL.iter().copied() {
            let group: Vec<_> = campaigns.iter().filter(|c| CampaignStatus::of(c, today) == status).collect();
            items.extend(group.iter().enumerate().map(|(index, campaign)| {
                Rc::new(CampaignListItem {
                    dto: (*campaign).clone(),
                    status,
                    when_text: when_text(campaign, status, today),
                    is_group_start: index == 0,
                    group_title: format!("{} · {}", status.group(), group.len()),
                    is_selected: Observable::default(),
                })
            }));
        }
        self.items.replace_all(items);
        self.sync_selection();
    }

    fn sync_selection(&self) {
        let shown = self.campaign.selected().map(|campaign| campaign.id);
        let item = self
            .items
            .with(|items| items.iter().find(|item| Some(item.dto.id) == shown).cloned());
        for other in self.items.to_vec() {
            other.is_selected.set(Some(other.dto.id) == shown);
        }
        self.item.set(item);
    }

    pub fn selected_item(&self) -> Option<Rc<CampaignListItem>> {
        self.item.get()
    }

    /// Une ligne choisie : l'editeur demande d'abord d'abandonner ses modifications ; refuse, la liste revient sur la campagne affichee.
    pub fn set_selected_item(&self, value: Option<Rc<CampaignListItem>>) {
        if let Some(item) = value {
            self.item.set(Some(item.clone()));
            self.campaign.select(item.dto.id);
            self.sync_selection();
        }
    }
}
