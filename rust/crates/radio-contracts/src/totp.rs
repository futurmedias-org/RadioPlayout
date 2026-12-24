//! Porté de `Totp.cs`.

use crate::api::LoginResponse;
use crate::record;

record! {
    /// Reponse a l'etape 1 d'un enrolement (contrat 1.20, ADR-0056), POST /api/auth/totp/enroll : la cle (`secret`, en base32, a recopier a la
    /// main), l'adresse otpauth:// du QR code et sa matrice (`qr_rows` : une chaine par ligne, « 1 » = module sombre, sans marge : au poste de
    /// laisser quatre modules blancs autour). Rendue seulement tant que l'enrolement n'est pas confirme, jamais apres.
    pub struct TotpEnrollmentDto {
        pub issuer: String,
        pub account: String,
        pub secret: String,
        pub otp_auth_uri: String,
        pub qr_rows: Vec<String>,
        pub digits: i32,
        pub period_seconds: i32,
    }
}

record! {
    /// Demande de la cle d'enrolement (contrat 1.20) : `challenge` vient de l'erreur totp_enrollment_required de POST /api/auth/login.
    pub struct TotpEnrollRequest {
        pub challenge: String,
    }
}

record! {
    /// Premier code de l'appli (contrat 1.20) : l'enrolement n'est effectif qu'avec lui ; la reponse ouvre la session et donne les codes de secours. Contrat 1.23 : `remember`,
    /// « Rester connecté », comme a `LoginRequest`.
    pub struct TotpEnrollConfirmRequest {
        pub challenge: String,
        pub code: String,
        pub client_name: Option<String>,
        pub remember: Option<bool>; omit_null,
    }
}

record! {
    /// Enrolement confirme (contrat 1.20) : la session ouverte, comme une connexion, et les codes de secours en clair. C'est la seule fois ou ils existent
    /// en clair : le serveur n'en garde que l'empreinte.
    pub struct TotpEnrollConfirmResponse {
        pub login: LoginResponse,
        pub recovery_codes: Vec<String>,
    }
}

record! {
    /// Code a 6 chiffres, ou code de secours (contrat 1.20) : `challenge` vient de l'erreur totp_required de POST /api/auth/login. Contrat 1.23 : `remember`,
    /// « Rester connecté », comme a `LoginRequest`.
    pub struct TotpVerifyRequest {
        pub challenge: String,
        pub code: String,
        pub client_name: Option<String>,
        pub remember: Option<bool>; omit_null,
    }
}

record! {
    /// Code du telephone redemande sur une session ouverte (contrat 1.23, POST /api/auth/totp/session, jeton porteur) : 6 chiffres ou code de secours, jamais le mot de passe. La reponse est
    /// celle d'un renouvellement, avec la prochaine echeance.
    pub struct TotpSessionRequest {
        pub code: String,
    }
}

/// Les mots de la double authentification (ADR-0056), les memes sur le poste et dans l'administration web : phrases courtes, sans jargon, jamais de nom de
/// station ni de numero de contrat. Le mot « TOTP » n'apparait pas a l'ecran.
pub mod totp_guide {

    /// Premier contrat mineur dont le poste sait franchir la double authentification : en dessous, le serveur repond 426 apres le bon mot de passe.
    pub const FIRST_CONTRACT_MINOR: i32 = 20;
    /// Nom affiche par l'appli du telephone, a cote du compte.
    pub const ISSUER: &str = "Radio Playout";
    pub const ENROLL_TITLE: &str = "Protégez votre compte";
    pub const ENROLL_INTRO: &str = "Votre mot de passe est bon. Reste une étape, une seule fois : relier votre téléphone à ce compte. Ensuite, à chaque connexion, le téléphone vous donnera un code à 6 chiffres.";
    pub const STEP1_TITLE: &str = "Installez une appli sur votre téléphone";
    pub const STEP1_TEXT: &str = "Au choix : Google Authenticator, Microsoft Authenticator, 2FAS ou Authy. Elles sont gratuites. Le trousseau de votre téléphone convient aussi, s'il propose les codes de validation. Vous en avez déjà une ? Passez à la suite.";
    pub const STEP2_TITLE: &str = "Scannez ce QR code";
    pub const STEP2_TEXT: &str = "Dans l'appli, touchez « + » ou « Ajouter un compte », puis visez ce QR code avec le téléphone.";
    pub const STEP2_MANUAL_LABEL: &str = "Le scan ne marche pas ? Choisissez « Saisir une clé » dans l'appli et recopiez ceci :";
    pub const STEP2_MANUAL_HINT: &str = "Laissez le type « basé sur le temps ».";
    pub const STEP2_DUPLICATE: &str =
        "Une ligne « Radio Playout » existe déjà pour ce compte dans l'appli ? Supprimez-la : seul ce QR code compte.";
    pub const STEP3_TITLE: &str = "Saisissez le code à 6 chiffres";
    pub const STEP3_TEXT: &str =
        "L'appli affiche maintenant « Radio Playout » et un code. Il change toutes les 30 secondes. Recopiez celui que vous voyez.";
    pub const RECOVERY_TITLE: &str = "Gardez vos codes de secours";
    pub const RECOVERY_INTRO: &str = "Votre téléphone est relié. Si vous le perdez, ces codes vous laissent entrer à sa place.";
    pub const RECOVERY_ONCE: &str = "Chaque code ne sert qu'une fois.";
    pub const RECOVERY_KEEP: &str =
        "Notez-les sur papier, ou dans un gestionnaire de mots de passe. Pas sur ce poste. Ils ne s'afficheront plus jamais.";
    pub const RECOVERY_CONTINUE: &str = "J'ai noté mes codes, continuer";
    pub const CODE_TITLE: &str = "Code de connexion";
    pub const CODE_INTRO: &str = "Ouvrez l'appli de votre téléphone et recopiez le code à 6 chiffres affiché à côté de « Radio Playout ».";
    pub const CODE_RECOVERY_HINT: &str = "Plus de téléphone ? Saisissez ici un de vos codes de secours. Sans code de secours, demandez à un administrateur de réinitialiser votre compte.";
    /// Code refuse a l'enrolement : le plus souvent l'heure du telephone.
    pub const ENROLL_INVALID: &str = "Ce code n'est pas le bon. Recopiez celui affiché en ce moment. Si le refus continue, mettez l'heure de votre téléphone en automatique.";
    /// Code ou code de secours refuse a la connexion.
    pub const CODE_INVALID: &str = "Ce code n'est pas le bon. Recopiez celui affiché en ce moment, ou un code de secours. Si le refus continue, mettez l'heure de votre téléphone en automatique.";
    /// Code exact, mais deja utilise pour ce compte (anti-rejeu).
    pub const CODE_REPLAYED: &str = "Ce code vient déjà de servir. Attendez le suivant, 30 secondes au plus, puis saisissez-le.";
    /// L'etape a depasse sa duree, ou le mot de passe a change entre-temps.
    pub const CHALLENGE_EXPIRED: &str = "Cette étape a expiré. Reconnectez-vous avec votre mot de passe.";
    /// Secret du compte illisible : la cle de chiffrement du serveur a ete perdue ou a change (ADR-0056).
    pub const UNREADABLE: &str = "Le serveur ne peut plus lire le lien avec votre téléphone. Saisissez un code de secours, ou demandez à un administrateur de réinitialiser votre compte.";
    /// Le serveur n'a aucune cle de chiffrement : il ne peut pas relier de telephone (ADR-0056).
    pub const KEY_UNAVAILABLE: &str = "Le serveur ne peut pas relier de téléphone pour l'instant. Prévenez l'administrateur.";
    // ------------------------------------------------------------------ code redemande sur une session ouverte (contrat 1.23)
    pub const REVERIFY_TITLE: &str = "Code de votre téléphone";
    /// Ce que fait le poste en attendant le code.
    pub const REVERIFY_WAITING: &str = "En attendant, ce poste montre l'antenne sans rien y changer. Elle continue de jouer.";
    /// Refus d'un geste tant que le code n'est pas donne (403 totp_session_required).
    pub const REVERIFY_REFUSED: &str = "Le serveur attend le code de votre téléphone : saisissez-le pour continuer.";
    /// Le compte n'a plus de telephone relie (reinitialise) : le code ne peut pas venir, il faut repasser par le mot de passe.
    pub const REVERIFY_NO_PHONE: &str =
        "Ce compte n'a plus de téléphone relié. Reconnectez-vous avec votre mot de passe : le poste vous fera relier votre téléphone.";

    /// « Par sécurité, le code de votre téléphone est redemandé toutes les 2 heures. » ; sans intervalle connu, sans durée.
    pub fn reverify_intro(minutes: Option<i32>) -> String {
        match minutes {
            Some(m) if m > 0 => format!(
                "Par sécurité, le code de votre téléphone est redemandé {}. L'antenne continue pendant que vous le saisissez.",
                every(m)
            ),
            _ => "Par sécurité, le code de votre téléphone est redemandé régulièrement. L'antenne continue pendant que vous le saisissez."
                .to_owned(),
        }
    }

    /// « toutes les 2 heures », « toutes les heures », « toutes les 90 minutes ».
    pub fn every(minutes: i32) -> String {
        match minutes {
            60 => "toutes les heures".to_owned(),
            m if m % 60 == 0 => format!("toutes les {} heures", m / 60),
            m => format!("toutes les {m} minutes"),
        }
    }

    /// « Il vous reste 3 codes de secours. », apres l'usage d'un code de secours.
    pub fn recovery_left(left: i32) -> String {
        match left {
        0 => "Code de secours accepté. C'était le dernier : générez-en d'autres dans « Mon compte » de l'administration, ou demandez à un administrateur.".to_owned(),
        1 => "Code de secours accepté. Il vous en reste 1.".to_owned(),
        n => format!("Code de secours accepté. Il vous en reste {n}."),
    }
    }
}
