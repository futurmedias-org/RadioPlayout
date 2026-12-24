using Microsoft.AspNetCore.Mvc;
using Radio.Server.Core.Updates;

using Radio.Contracts;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Versions du poste servies par ce serveur (ADR-0055, administrateur de tout le serveur) : la version de chaque systeme, le lien de son installateur pour une premiere
/// installation, ce que propose la source et ce qui retient une version plus recente. Les postes installes se mettent a jour seuls depuis ce flux.
/// </summary>
[Need(Perm.ServeurPostes)]
public sealed class PostesModel : AdminPageModel
{
    private const string Here = "/admin/postes";

    public override string Title => "Postes";
    public override string Nav => "postes";

    public IReadOnlyList<PosteFeedStatus> Channels { get; private set; } = Array.Empty<PosteFeedStatus>();
    public string? Source => Api.PosteFeed?.SourceLabel;
    public bool HasFeed => !string.IsNullOrWhiteSpace(Api.UpdatesRoot);

    public void OnGet()
        => Channels = Api.PosteFeed?.Status() ?? (HasFeed ? PosteFeedMirror.ReadServed(Api.UpdatesRoot!) : Array.Empty<PosteFeedStatus>());

    public async Task<IActionResult> OnPostCheckAsync()
    {
        if (Api.PosteFeed is not { } feed) return Fail("Aucune source de versions sur ce serveur : RADIO_UPDATES_SOURCE n'est pas réglée.", Here);
        feed.RunNow();
        await AuditAsync("poste.updates.check", null, "reprise des versions du poste demandée");
        return Done("Vérification lancée : une nouvelle version se télécharge en arrière-plan, actualisez la page dans une minute.", Here);
    }

    public static string SystemLabel(string channel) => channel switch { "win" => "Windows", "osx" => "macOS", _ => channel };

    public static string SystemDetail(string channel) => channel switch
    {
        "win" => "Windows 10 ou 11, 64 bits. SmartScreen avertit au premier lancement de l'installateur tant qu'il n'est pas signé : « Informations complémentaires », puis « Exécuter quand même ».",
        "osx" => "Mac Apple Silicon, macOS 12 ou plus. Tant que l'installateur n'est pas notarisé : Réglages Système, Confidentialité et sécurité, « Ouvrir quand même ».",
        _ => "",
    };
}
