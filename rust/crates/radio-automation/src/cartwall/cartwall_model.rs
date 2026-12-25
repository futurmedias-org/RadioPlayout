//! Porte de `CartwallModel.cs`.

use radio_contracts::{ArgumentError, CuePointsDto, ItemKind, record, wire_enum};
use uuid::Uuid;

use crate::automation_json;

wire_enum! {
    pub enum CartwallMode { Solo = 0, Mix = 1 }
}

record! {
    /// Une cellule de cartwall : quoi jouer, comment l'afficher, comment l'arreter.
    pub struct CartCell {
        pub index: i32,
        pub label: String,
        pub color: String,
        pub file_path: Option<String>,
        pub media_item_id: Option<i64>,
        pub duration_ms: i32,
        pub cues: CuePointsDto,
        pub fade_out_ms: i32 = 500,
        pub r#loop: bool,
        pub kind: ItemKind = ItemKind::Jingle,
        pub media_title: Option<String>,
    }
    computed { has_content: bool }
}

impl CartCell {
    pub fn has_content(&self) -> bool {
        self.file_path.as_deref().is_some_and(|p| !p.is_empty())
    }

    pub fn empty(index: i32) -> Self {
        CartCell {
            index,
            color: "#7A8A99".to_owned(),
            ..Default::default()
        }
    }
}

record! {
    pub struct CartPage {
        pub id: String = Uuid::new_v4().simple().to_string(),
        pub name: String = "PAGE".to_owned(),
        pub columns: i32 = 4,
        pub rows: i32 = 3,
        pub cells: Vec<CartCell>,
    }
    computed { capacity: i32 }
}

impl CartPage {
    pub fn capacity(&self) -> i32 {
        self.columns.wrapping_mul(self.rows)
    }

    /// La cellule `index`, ou une cellule vide.
    pub fn cell(&self, index: i32) -> CartCell {
        self.cells
            .iter()
            .find(|c| c.index == index)
            .cloned()
            .unwrap_or_else(|| CartCell::empty(index))
    }

    /// Remplace la cellule de meme numero ; une cellule sans contenu ni libelle est seulement retiree.
    pub fn set(&mut self, cell: CartCell) {
        self.clear(cell.index);
        if cell.has_content() || !cell.label.is_empty() {
            self.cells.push(cell);
        }
        self.cells.sort_by_key(|c| c.index);
    }

    pub fn clear(&mut self, index: i32) {
        self.cells.retain(|c| c.index != index);
    }
}

record! {
    /// Disposition complete d'un cartwall (par station). JSON versionne.
    pub struct CartwallLayout {
        pub version: i32 = 1,
        pub mode: CartwallMode,
        pub default_fade_out_ms: i32 = 500,
        pub pages: Vec<CartPage>,
    }
}

impl CartwallLayout {
    /// Disposition de depart : `JINGLES`, puis `PAGE 2`… (2 pages de 4 x 3 par defaut en C#). `Default` donne une disposition sans page.
    pub fn with_pages(pages: usize, columns: i32, rows: i32) -> Self {
        let page = |i| CartPage {
            name: if i == 0 { "JINGLES".to_owned() } else { format!("PAGE {}", i + 1) },
            columns,
            rows,
            ..Default::default()
        };
        CartwallLayout {
            pages: (0..pages).map(page).collect(),
            ..Default::default()
        }
    }

    pub fn standard() -> Self {
        Self::with_pages(2, 4, 3)
    }

    pub fn to_json(&self) -> String {
        automation_json::to_string(self)
    }

    /// Relit une disposition ; les tailles de page sont ramenees entre 1 et 12, les cellules hors page sont retirees.
    pub fn from_json(json: &str) -> Result<Self, ArgumentError> {
        let layout: Option<Self> = automation_json::from_str(json).map_err(|e| ArgumentError(e.to_string()))?;
        let mut layout = layout.ok_or_else(|| ArgumentError("cartwall : JSON vide".to_owned()))?;
        if layout.version != 1 {
            return Err(ArgumentError(format!("cartwall : version {} non supportee", layout.version)));
        }
        for page in &mut layout.pages {
            page.columns = page.columns.clamp(1, 12);
            page.rows = page.rows.clamp(1, 12);
            let capacity = page.capacity();
            page.cells.retain(|c| (0..capacity).contains(&c.index));
        }
        Ok(layout)
    }

    /// Raccourci standard d'une cellule : F1-F12 puis Maj+F1-F12 (24 cellules visibles au clavier).
    pub fn hotkey_for(index: i32) -> Option<String> {
        match index {
            ..12 => Some(format!("F{}", index + 1)),
            12..24 => Some(format!("Maj+F{}", index - 11)),
            _ => None,
        }
    }
}
