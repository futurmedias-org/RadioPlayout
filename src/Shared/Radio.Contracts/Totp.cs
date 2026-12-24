using System.Text.Json.Serialization;

namespace Radio.Contracts;

/// <summary>
/// Reponse a l'etape 1 d'un enrolement (contrat 1.20, ADR-0056), POST /api/auth/totp/enroll : la cle (<see cref="Secret"/>, en base32, a recopier a la
/// main), l'adresse otpauth:// du QR code et sa matrice (<see cref="QrRows"/> : une chaine par ligne, « 1 » = module sombre, sans marge : au poste de
/// laisser quatre modules blancs autour). Rendue seulement tant que l'enrolement n'est pas confirme, jamais apres.
/// </summary>
public sealed record TotpEnrollmentDto(string Issuer, string Account, string Secret, string OtpAuthUri, IReadOnlyList<string> QrRows, int Digits, int PeriodSeconds);

/// <summary>Demande de la cle d'enrolement (contrat 1.20) : <paramref name="Challenge"/> vient de l'erreur totp_enrollment_required de POST /api/auth/login.</summary>
public sealed record TotpEnrollRequest(string Challenge);

/// <summary>
/// Premier code de l'appli (contrat 1.20) : l'enrolement n'est effectif qu'avec lui ; la reponse ouvre la session et donne les codes de secours. Contrat 1.23 : <paramref name="Remember"/>,
/// « Rester connecté », comme a <see cref="LoginRequest"/>.
/// </summary>
public sealed record TotpEnrollConfirmRequest(string Challenge, string Code, string? ClientName, [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? Remember = null);

/// <summary>
/// Enrolement confirme (contrat 1.20) : la session ouverte, comme une connexion, et les codes de secours en clair. C'est la seule fois ou ils existent
/// en clair : le serveur n'en garde que l'empreinte.
/// </summary>
public sealed record TotpEnrollConfirmResponse(LoginResponse Login, IReadOnlyList<string> RecoveryCodes);

/// <summary>
/// Code a 6 chiffres, ou code de secours (contrat 1.20) : <paramref name="Challenge"/> vient de l'erreur totp_required de POST /api/auth/login. Contrat 1.23 : <paramref name="Remember"/>,
/// « Rester connecté », comme a <see cref="LoginRequest"/>.
/// </summary>
public sealed record TotpVerifyRequest(string Challenge, string Code, string? ClientName, [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] bool? Remember = null);

/// <summary>
/// Code du telephone redemande sur une session ouverte (contrat 1.23, POST /api/auth/totp/session, jeton porteur) : 6 chiffres ou code de secours, jamais le mot de passe. La reponse est
/// celle d'un renouvellement, avec la prochaine echeance.
/// </summary>
public sealed record TotpSessionRequest(string Code);

/// <summary>
/// Les mots de la double authentification (ADR-0056), les memes sur le poste et dans l'administration web : phrases courtes, sans jargon, jamais de nom de
/// station ni de numero de contrat. Le mot « TOTP » n'apparait pas a l'ecran.
/// </summary>
public static class TotpGuide
{
    /// <summary>Premier contrat mineur dont le poste sait franchir la double authentification : en dessous, le serveur repond 426 apres le bon mot de passe.</summary>
    public const int FirstContractMinor = 20;

    /// <summary>Nom affiche par l'appli du telephone, a cote du compte.</summary>
    public const string Issuer = "Radio Playout";

    public const string EnrollTitle = "Protégez votre compte";
    public const string EnrollIntro = "Votre mot de passe est bon. Reste une étape, une seule fois : relier votre téléphone à ce compte. Ensuite, à chaque connexion, le téléphone vous donnera un code à 6 chiffres.";

    public const string Step1Title = "Installez une appli sur votre téléphone";
    public const string Step1Text = "Au choix : Google Authenticator, Microsoft Authenticator, 2FAS ou Authy. Elles sont gratuites. Le trousseau de votre téléphone convient aussi, s'il propose les codes de validation. Vous en avez déjà une ? Passez à la suite.";

    public const string Step2Title = "Scannez ce QR code";
    public const string Step2Text = "Dans l'appli, touchez « + » ou « Ajouter un compte », puis visez ce QR code avec le téléphone.";
    public const string Step2ManualLabel = "Le scan ne marche pas ? Choisissez « Saisir une clé » dans l'appli et recopiez ceci :";
    public const string Step2ManualHint = "Laissez le type « basé sur le temps ».";
    public const string Step2Duplicate = "Une ligne « " + Issuer + " » existe déjà pour ce compte dans l'appli ? Supprimez-la : seul ce QR code compte.";

    public const string Step3Title = "Saisissez le code à 6 chiffres";
    public const string Step3Text = "L'appli affiche maintenant « " + Issuer + " » et un code. Il change toutes les 30 secondes. Recopiez celui que vous voyez.";

    public const string RecoveryTitle = "Gardez vos codes de secours";
    public const string RecoveryIntro = "Votre téléphone est relié. Si vous le perdez, ces codes vous laissent entrer à sa place.";
    public const string RecoveryOnce = "Chaque code ne sert qu'une fois.";
    public const string RecoveryKeep = "Notez-les sur papier, ou dans un gestionnaire de mots de passe. Pas sur ce poste. Ils ne s'afficheront plus jamais.";
    public const string RecoveryContinue = "J'ai noté mes codes, continuer";

    public const string CodeTitle = "Code de connexion";
    public const string CodeIntro = "Ouvrez l'appli de votre téléphone et recopiez le code à 6 chiffres affiché à côté de « " + Issuer + " ».";
    public const string CodeRecoveryHint = "Plus de téléphone ? Saisissez ici un de vos codes de secours. Sans code de secours, demandez à un administrateur de réinitialiser votre compte.";

    /// <summary>Code refuse a l'enrolement : le plus souvent l'heure du telephone.</summary>
    public const string EnrollInvalid = "Ce code n'est pas le bon. Recopiez celui affiché en ce moment. Si le refus continue, mettez l'heure de votre téléphone en automatique.";
    /// <summary>Code ou code de secours refuse a la connexion.</summary>
    public const string CodeInvalid = "Ce code n'est pas le bon. Recopiez celui affiché en ce moment, ou un code de secours. Si le refus continue, mettez l'heure de votre téléphone en automatique.";
    /// <summary>Code exact, mais deja utilise pour ce compte (anti-rejeu).</summary>
    public const string CodeReplayed = "Ce code vient déjà de servir. Attendez le suivant, 30 secondes au plus, puis saisissez-le.";
    /// <summary>L'etape a depasse sa duree, ou le mot de passe a change entre-temps.</summary>
    public const string ChallengeExpired = "Cette étape a expiré. Reconnectez-vous avec votre mot de passe.";
    /// <summary>Secret du compte illisible : la cle de chiffrement du serveur a ete perdue ou a change (ADR-0056).</summary>
    public const string Unreadable = "Le serveur ne peut plus lire le lien avec votre téléphone. Saisissez un code de secours, ou demandez à un administrateur de réinitialiser votre compte.";

    /// <summary>Le serveur n'a aucune cle de chiffrement : il ne peut pas relier de telephone (ADR-0056).</summary>
    public const string KeyUnavailable = "Le serveur ne peut pas relier de téléphone pour l'instant. Prévenez l'administrateur.";

    // ------------------------------------------------------------------ code redemande sur une session ouverte (contrat 1.23)

    public const string ReverifyTitle = "Code de votre téléphone";
    /// <summary>« Par sécurité, le code de votre téléphone est redemandé toutes les 2 heures. » ; sans intervalle connu, sans durée.</summary>
    public static string ReverifyIntro(int? minutes) => minutes is > 0 and var m
        ? $"Par sécurité, le code de votre téléphone est redemandé {Every(m)}. L'antenne continue pendant que vous le saisissez."
        : "Par sécurité, le code de votre téléphone est redemandé régulièrement. L'antenne continue pendant que vous le saisissez.";
    /// <summary>Ce que fait le poste en attendant le code.</summary>
    public const string ReverifyWaiting = "En attendant, ce poste montre l'antenne sans rien y changer. Elle continue de jouer.";
    /// <summary>Refus d'un geste tant que le code n'est pas donne (403 totp_session_required).</summary>
    public const string ReverifyRefused = "Le serveur attend le code de votre téléphone : saisissez-le pour continuer.";
    /// <summary>Le compte n'a plus de telephone relie (reinitialise) : le code ne peut pas venir, il faut repasser par le mot de passe.</summary>
    public const string ReverifyNoPhone = "Ce compte n'a plus de téléphone relié. Reconnectez-vous avec votre mot de passe : le poste vous fera relier votre téléphone.";

    /// <summary>« toutes les 2 heures », « toutes les heures », « toutes les 90 minutes ».</summary>
    public static string Every(int minutes) => minutes % 60 == 0
        ? (minutes == 60 ? "toutes les heures" : $"toutes les {minutes / 60} heures")
        : $"toutes les {minutes} minutes";

    /// <summary>« Il vous reste 3 codes de secours. », apres l'usage d'un code de secours.</summary>
    public static string RecoveryLeft(int left) => left switch
    {
        0 => "Code de secours accepté. C'était le dernier : générez-en d'autres dans « Mon compte » de l'administration, ou demandez à un administrateur.",
        1 => "Code de secours accepté. Il vous en reste 1.",
        _ => $"Code de secours accepté. Il vous en reste {left}.",
    };
}
