using Radio.Server.Core.Updates;

using Radio.Contracts;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Telechargement du poste (ADR-0055), pour tout compte connecte : un animateur peut venir ici seulement pour installer son poste, sans rien voir de l'administration. Page en lecture
/// seule : la version servie et son installateur pour chaque systeme, les etapes de l'installation et l'adresse a saisir ensuite. L'etat de la source reste sur <see cref="PostesModel"/>.
/// </summary>
[SignedInPage("installer son poste : ouvert à tout compte connecté, ADR-0055")]
public sealed class TelechargerModel : AdminPageModel
{
    public override string Title => "Télécharger le poste";
    public override string Nav => "telecharger";

    public IReadOnlyList<PosteFeedStatus> Channels { get; private set; } = Array.Empty<PosteFeedStatus>();

    /// <summary>L'adresse par laquelle ce navigateur joint le serveur : c'est celle a saisir dans le poste.</summary>
    public string ServerAddress => $"{Request.Scheme}://{Request.Host.Value}";

    public bool HasAnyVersion => Channels.Any(c => c.SetupFile is not null);

    public void OnGet()
        => Channels = Api.PosteFeed?.Status() ?? (string.IsNullOrWhiteSpace(Api.UpdatesRoot) ? Array.Empty<PosteFeedStatus>() : PosteFeedMirror.ReadServed(Api.UpdatesRoot));

    public static string Requirements(string channel) => channel switch
    {
        "win" => "Windows 10 ou 11, 64 bits",
        "osx" => "Mac Apple Silicon (M1 et suivants), macOS 12 ou plus",
        _ => "",
    };

    public static IReadOnlyList<string> Steps(string channel) => channel switch
    {
        "win" => new[]
        {
            "Lancez le programme téléchargé. Aucun droit d'administrateur n'est demandé.",
            "Si Windows affiche « Windows a protégé votre ordinateur », cliquez sur « Informations complémentaires », puis « Exécuter quand même ». Cela n'arrive qu'une fois.",
            "Radio Playout s'ouvre et un raccourci apparaît sur le Bureau.",
        },
        "osx" => new[]
        {
            "Ouvrez le paquet téléchargé et suivez l'installation.",
            "Si macOS refuse de l'ouvrir : Réglages Système, Confidentialité et sécurité, puis « Ouvrir quand même ». Cela n'arrive qu'une fois.",
            "Radio Playout s'ouvre et reste dans le dossier Applications.",
        },
        _ => Array.Empty<string>(),
    };
}
