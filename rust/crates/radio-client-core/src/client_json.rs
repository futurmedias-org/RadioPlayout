//! Corps de requête nommés du poste. Porte de `ClientJson.cs` ; le reste de ce fichier (contextes générés pour l'AOT) n'a pas d'équivalent : `radio_contracts::json` fait le travail.

use indexmap::IndexMap;
use radio_contracts::{StationSummaryDto, UserDto, record};
use uuid::Uuid;

/// Corps vide « {} ».
pub(crate) type EmptyBody = IndexMap<String, i32>;

record! {
    /// `{ "position": n }` : déplacement d'une ligne de log.
    pub struct PositionBody {
        pub position: i32,
    }
}

record! {
    /// `{ "position": n, "mediaItemId": id }` : insertion dans une heure de log.
    pub struct InsertEntryBody {
        pub position: i32,
        pub media_item_id: i64,
    }
}

record! {
    /// `{ "fromDay", "toDay", "logListId" }` : copie d'une journée de grille.
    pub struct CopyDayBody {
        pub from_day: i32,
        pub to_day: i32,
        pub log_list_id: i32,
    }
}

record! {
    /// `{ "clientId", "clientName", "force" }` : demande du verrou d'antenne (studio local).
    pub struct ControlRequestBody {
        pub client_id: String,
        pub client_name: String,
        pub force: bool,
    }
}

record! {
    /// `{ "clientId", "token" }` : restitution du verrou d'antenne.
    pub struct ControlReleaseBody {
        pub client_id: String,
        pub token: Uuid,
    }
}

record! {
    /// Réponse de `GET /api/auth/me`.
    pub struct MeResponse {
        pub user: UserDto,
        pub stations: Vec<StationSummaryDto>,
    }
}
