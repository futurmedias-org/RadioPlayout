using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Destinataire des commandes d'antenne de la fenetre quand le poste est relie a un serveur. Chaque appel renvoie
/// null si la commande est acceptee, sinon un message francais a afficher (jamais d'exception vers la vue).
/// En son absence (mode demonstration), MainViewModel simule l'enchainement localement.
/// </summary>
public interface IAirController
{
    Task<string?> PlayNextAsync();
    Task<string?> FadeAsync();
    Task<string?> StopAsync();
    /// <summary>STOP / FADE d'un deck : cette ligne seulement. Par defaut, tout l'antenne (doubles de test, anciens controleurs).</summary>
    Task<string?> StopEntryAsync(long entryId) => StopAsync();
    Task<string?> FadeEntryAsync(long entryId) => FadeAsync();
    Task<string?> SetModeAsync(PlayoutMode mode);
    Task<string?> MakeNextAsync(long entryId);
    /// <summary>Deplace une ligne encore en attente a l'index donne de la playlist (le moteur borne a la zone en attente).</summary>
    Task<string?> MoveAsync(long entryId, int newIndex);
    /// <summary>Place l'element en suivant et enchaine tout de suite (bouton ON de la playlist).</summary>
    Task<string?> PlayNowAsync(long entryId);
    /// <summary>Remet un element deja joue en attente juste apres l'element courant (recycler).</summary>
    Task<string?> RecycleAsync(long entryId);
    Task<string?> RemoveAsync(long entryId);
    /// <summary>Insere un element de la mediatheque en suivant ou en fin de playlist.</summary>
    Task<string?> InsertAsync(long mediaItemId, bool atEnd);
    /// <summary>Insertion a une position precise (glisser-deposer depuis la mediatheque) ; par defaut, en suivant.</summary>
    Task<string?> InsertAtAsync(long mediaItemId, int index) => InsertAsync(mediaItemId, false);
    /// <summary>Pause de l'antenne (players figes) et reprise.</summary>
    Task<string?> PauseAsync();
    Task<string?> UnpauseAsync();
    /// <summary>Vrai quand le fader de deck agit (studio local) ; en telecommande le fader est masque.</summary>
    bool CanSetGain { get; }
    Task<string?> SetGainAsync(long entryId, double gainDb);
    /// <summary>Marqueurs revises d'une ligne (editeur de mix) : segue, fondus, cue-in/out de la ligne, pas du titre.</summary>
    Task<string?> SetCuesAsync(long entryId, CuePointsDto cues);
    /// <summary>Retire les lignes deja passees (jouees, sautees, en erreur) ; la ligne a l'antenne et ce qui reste a venir restent. Par defaut indisponible (doubles de test, anciens controleurs).</summary>
    Task<string?> ClearPlayedAsync() => Task.FromResult<string?>("Nettoyage de la playlist indisponible sur ce poste.");
    /// <summary>Charger des maintenant la prochaine heure planifiee (la programmation vit sur le serveur : toujours la telecommande).</summary>
    Task<string?> LoadNextHourAsync() => Task.FromResult<string?>("Chargement d'heure indisponible sur ce poste.");
    /// <summary>
    /// « Charger une heure » (contrat 1.16) : l'heure de log choisie (debut d'heure UTC) en suivant, calee sur l'heure (lignes passees
    /// « expirées », reprise a la ligne prevue maintenant) ou entiere ; toujours la telecommande, la programmation est sur le serveur.
    /// </summary>
    Task<string?> LoadHourAsync(DateTime hourStartUtc, bool atCurrentTime) => Task.FromResult<string?>("Chargement d'heure indisponible sur ce poste.");
    /// <summary>Retire les lignes a venir d'une heure de log (contrat 1.17) ; la ligne a l'antenne va au bout, l'heure ne revient pas d'elle-meme.</summary>
    Task<string?> RemoveHourAsync(DateTime hourStartUtc) => Task.FromResult<string?>("Retirer une heure est indisponible sur ce poste.");
    /// <summary>Vide tout ce qui reste a venir ; l'element en cours va jusqu'au bout (en AUTO, la categorie de secours prend le relais).</summary>
    Task<string?> ClearPendingAsync() => Task.FromResult<string?>("Vider la playlist est indisponible sur ce poste.");
    /// <summary>
    /// Pose, deplace ou retire (null) la voix posee pendant une ligne (contrat 1.6, complement ADR-0014 du 2026-10-01). <paramref name="localFile"/> :
    /// le fichier de la voix lisible sur ce poste (studio local) ; la voix envoyee au serveur porte son voice track et son chemin serveur.
    /// </summary>
    Task<string?> SetOverlayAsync(long entryId, VoiceOverlayDto? overlay, string? localFile = null) => Task.FromResult<string?>("Voix posée indisponible sur ce poste.");
    /// <summary>
    /// Avis de la derniere commande acceptee : une insertion recalee le dit (« placé après l'écran « … » : un écran ne se
    /// coupe pas ») ; null sinon. Par defaut, aucun avis (doubles de test, anciens controleurs).
    /// </summary>
    string? LastNotice => null;

    /// <summary>
    /// Index reel, dans la playlist de celui qui tient l'antenne, de la ligne posee par la derniere insertion acceptee (apres recalage par les
    /// gardes du direct) ; null s'il n'est pas connu. Un depot de plusieurs elements pose chacun juste apres le precedent.
    /// </summary>
    int? LastInsertedIndex => null;
}

/// <summary>Telecommande : les commandes partent au serveur par l'API ; le serveur repond avec son etat.</summary>
public sealed class RemoteAirController : IAirController
{
    private readonly HttpStationLink _link;

    public RemoteAirController(HttpStationLink link) => _link = link;

    /// <summary>Etat renvoye avec la derniere reponse (la liaison l'applique sans attendre le WebSocket).</summary>
    public event Action<StationStateDto>? StateReturned;

    /// <summary>Message du serveur joint a la derniere commande acceptee (insertion recalee) ; null sinon.</summary>
    public string? LastNotice { get; private set; }

    /// <summary>Index de la ligne posee par la derniere insertion, lu dans l'etat renvoye par le serveur ; null s'il n'est pas connu.</summary>
    public int? LastInsertedIndex { get; private set; }

    /// <summary>
    /// La ligne posee : celle de cet element portant le plus grand identifiant (le serveur les attribue en croissant, la derniere insertion a le
    /// plus recent). Null sans element ou sans ligne correspondante.
    /// </summary>
    internal static int? InsertedIndex(IReadOnlyList<PlaylistEntryDto> playlist, long? mediaItemId)
    {
        if (mediaItemId is not { } media) return null;
        int best = -1;
        for (int i = 0; i < playlist.Count; i++)
            if (playlist[i].MediaItemId == media && (best < 0 || playlist[i].Id > playlist[best].Id)) best = i;
        return best < 0 ? null : best;
    }

    public Task<string?> PlayNextAsync() => SendAsync(new AirCommandDto("PlayNext"));
    public Task<string?> FadeAsync() => SendAsync(new AirCommandDto("Fade"));
    public Task<string?> StopAsync() => SendAsync(new AirCommandDto("Stop"));
    public Task<string?> StopEntryAsync(long entryId) => SendAsync(new AirCommandDto("StopEntry", EntryId: entryId));
    public Task<string?> FadeEntryAsync(long entryId) => SendAsync(new AirCommandDto("FadeEntry", EntryId: entryId));
    public Task<string?> SetModeAsync(PlayoutMode mode) => SendAsync(new AirCommandDto("SetMode", Mode: (int)mode));
    public Task<string?> MakeNextAsync(long entryId) => SendAsync(new AirCommandDto("MakeNext", EntryId: entryId));
    public Task<string?> MoveAsync(long entryId, int newIndex) => SendAsync(new AirCommandDto("Move", EntryId: entryId, Index: newIndex));
    public Task<string?> PlayNowAsync(long entryId) => SendAsync(new AirCommandDto("PlayNow", EntryId: entryId));
    public Task<string?> RecycleAsync(long entryId) => SendAsync(new AirCommandDto("Recycle", EntryId: entryId));
    public Task<string?> RemoveAsync(long entryId) => SendAsync(new AirCommandDto("Remove", EntryId: entryId));
    public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => SendAsync(new AirCommandDto("Insert", MediaItemId: mediaItemId, Position: (int)(atEnd ? InsertPosition.End : InsertPosition.Next)));
    public Task<string?> InsertAtAsync(long mediaItemId, int index) => SendAsync(new AirCommandDto("Insert", MediaItemId: mediaItemId, Index: index, Position: (int)InsertPosition.Next));
    public Task<string?> PauseAsync() => SendAsync(new AirCommandDto("Pause"));
    public Task<string?> UnpauseAsync() => SendAsync(new AirCommandDto("Unpause"));
    public bool CanSetGain => false;
    public Task<string?> SetGainAsync(long entryId, double gainDb) => Task.FromResult<string?>("Le fader de deck n'agit qu'en studio local.");
    public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => SendAsync(new AirCommandDto("SetCues", EntryId: entryId, Cues: cues));
    public Task<string?> ClearPlayedAsync() => SendAsync(new AirCommandDto("ClearPlayed"));
    public Task<string?> LoadNextHourAsync() => SendAsync(new AirCommandDto("LoadNextHour"));
    public Task<string?> LoadHourAsync(DateTime hourStartUtc, bool atCurrentTime)
        => SendAsync(new AirCommandDto("LoadHour", HourUtc: DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc), AtCurrentTime: atCurrentTime));
    public Task<string?> RemoveHourAsync(DateTime hourStartUtc) => SendAsync(new AirCommandDto("RemoveHour", HourUtc: DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc)));
    public Task<string?> ClearPendingAsync() => SendAsync(new AirCommandDto("ClearPending"));
    public Task<string?> SetOverlayAsync(long entryId, VoiceOverlayDto? overlay, string? localFile = null)
        => SendAsync(overlay is null ? new AirCommandDto("ClearOverlay", EntryId: entryId) : new AirCommandDto("SetOverlay", EntryId: entryId, Overlay: overlay));

    private async Task<string?> SendAsync(AirCommandDto cmd)
    {
        try
        {
            if (cmd.Kind == "Insert") LastInsertedIndex = null;
            var r = await _link.CommandAsync(cmd);
            if (r.State is not null) StateReturned?.Invoke(r.State);
            LastNotice = r.Accepted ? r.Message : null;
            if (cmd.Kind == "Insert" && r.Accepted && r.State is { } state) LastInsertedIndex = InsertedIndex(state.Playlist, cmd.MediaItemId);
            return r.Accepted ? null : r.Message ?? "Commande refusée par le serveur.";
        }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.Forbidden) { return ex.Error?.Permission is { } missing ? $"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(missing)} » sur cette station." : "Votre compte n'a pas le droit de piloter l'antenne."; }
        catch (Exception ex) { return "Serveur injoignable : " + ex.Message; }
    }
}

/// <summary>Studio local : les commandes vont au moteur d'automation du poste (la carte son locale est a l'antenne).</summary>
public sealed class LocalAirController : IAirController
{
    private readonly ClientSession _session;

    public LocalAirController(ClientSession session) => _session = session;

    private Radio.Automation.AutomationEngine? Engine => _session.HoldsAir ? _session.LocalEngine : null;

    /// <summary>
    /// Moteur local pour un geste de transport, ou le refus : ce poste ne tient pas l'antenne, ou l'automation est en AUTO (meme regle que le
    /// serveur, <see cref="Radio.Automation.AutoTransportLock"/>, complement ADR-0008 du 2026-10). L'automation du moteur local n'est pas bloquee.
    /// </summary>
    private Radio.Automation.AutomationEngine? Transport(string kind, out Task<string?> refusal)
    {
        refusal = Ok();
        if (Engine is not { } e) { refusal = NotHeld(); return null; }
        if (Radio.Automation.AutoTransportLock.Blocks(e.Mode, kind)) { refusal = Task.FromResult<string?>(Radio.Automation.AutoTransportLock.Refusal); return null; }
        return e;
    }

    public Task<string?> PlayNextAsync() { if (Transport("PlayNext", out var refusal) is not { } e) return refusal; e.PlayNext(); return Ok(); }
    public Task<string?> FadeAsync() { if (Transport("Fade", out var refusal) is not { } e) return refusal; e.FadeCurrent(); return Ok(); }
    public Task<string?> StopAsync() { if (Transport("Stop", out var refusal) is not { } e) return refusal; e.StopAll(); return Ok(); }
    public Task<string?> StopEntryAsync(long entryId) { if (Transport("StopEntry", out var refusal) is not { } e) return refusal; e.StopEntry(entryId); return Ok(); }
    public Task<string?> FadeEntryAsync(long entryId) { if (Transport("FadeEntry", out var refusal) is not { } e) return refusal; e.FadeEntry(entryId); return Ok(); }
    public Task<string?> SetModeAsync(PlayoutMode mode) { if (Engine is not { } e) return NotHeld(); e.Mode = (Radio.Automation.PlayoutMode)(int)mode; return Ok(); }

    /// <summary>La ligne est deja engagee par le moteur du poste (studio local) ; faux sans antenne tenue.</summary>
    public bool IsCommitted(long entryId) => Engine?.IsCommitted(entryId) == true;

    // Gardes du direct (complement ADR-0008 du 2026-11-15) : la meme regle que le serveur (PlaylistEditRules), avec l'etat reel du
    // moteur du poste (ligne engagee, reste a l'antenne, AUTO). Rien ne passe devant une ligne qui part, ni au milieu d'un ecran.

    public Task<string?> MakeNextAsync(long entryId) => Edit(entryId, Radio.Automation.PlaylistEdit.MakeNext);

    public Task<string?> MoveAsync(long entryId, int newIndex) => Edit(entryId, Radio.Automation.PlaylistEdit.Move, newIndex);

    public Task<string?> RemoveAsync(long entryId) => Edit(entryId, Radio.Automation.PlaylistEdit.Remove);

    /// <summary>Juge et applique sous le verrou de la playlist du moteur (PlaylistEditRules.Apply, comme le serveur) ; rend le refus, null si applique.</summary>
    private Task<string?> Edit(long entryId, Radio.Automation.PlaylistEdit edit, int toIndex = 0)
    {
        if (Engine is not { } e) return NotHeld();
        var verdict = Radio.Automation.PlaylistEditRules.Apply(e.Playlist, entryId, edit, e.EditContext(), toIndex);
        if (verdict.Allowed) return Ok();
        return Task.FromResult<string?>(verdict.Refusal == Radio.Automation.PlaylistEditRules.Gone ? "Cet élément n'est plus en attente." : verdict.Refusal);
    }

    public Task<string?> PlayNowAsync(long entryId)
    {
        if (Transport("PlayNow", out var refusal) is not { } e) return refusal;
        if (!e.Playlist.MakeNext(entryId)) return Task.FromResult<string?>("Cet élément n'est plus en attente.");
        e.PlayNext();
        return Ok();
    }

    /// <summary>
    /// Recycler = inserer une copie au premier rang a venir : memes gardes et meme recalage que l'insertion (complement ADR-0008 du 2026-11-15,
    /// comme la commande Recycle du serveur) ; jamais devant le suivant qui part ni au milieu d'un ecran commence, et le recalage se dit.
    /// </summary>
    public Task<string?> RecycleAsync(long entryId)
    {
        if (Engine is not { } e) return NotHeld();
        if (e.Playlist.RecycledCopyOf(entryId) is not { } copy) return Task.FromResult<string?>("Seul un élément déjà joué peut être recyclé.");
        LastNotice = Radio.Automation.PlaylistEditRules.ApplyInsert(e.Playlist, copy, 0, e.EditContext()).Verdict.Moved;
        return Ok();
    }

    /// <summary>Fabrique une ligne de playlist a partir d'un element de la mediatheque (fiche + chemin local) ; fournie par la racine de composition.</summary>
    public Func<long, Task<Radio.Automation.PlaylistEntry?>>? EntryFactory { get; set; }

    public async Task<string?> InsertAtAsync(long mediaItemId, int index)
    {
        LastInsertedIndex = null;
        if (Engine is not { } e) return "Ce poste ne tient pas l'antenne.";
        if (EntryFactory is null) return "Insertion locale indisponible sur ce poste.";
        var entry = await EntryFactory(mediaItemId);
        if (entry is null) return $"Élément #{mediaItemId} introuvable ou fichier illisible depuis ce poste.";
        entry.Origin = Radio.Automation.EntryOrigin.Manual; // insertion a la main : passe apres l'heure fixe si elle n'a pas eu le temps de partir
        // Gardes du direct : jamais devant ce qui part, jamais au milieu d'un ecran ; l'index est recale sous le verrou, jamais refuse.
        var (verdict, _) = Radio.Automation.PlaylistEditRules.ApplyInsert(e.Playlist, entry, index, e.EditContext());
        LastNotice = verdict.Moved;
        LastInsertedIndex = verdict.Index;
        return null;
    }

    /// <summary>Recalage de la derniere insertion (« placé après … ») ; null si elle est allee ou demande.</summary>
    public string? LastNotice { get; private set; }

    /// <summary>Index de la ligne posee par la derniere insertion (verdict juge sous le verrou de la playlist du moteur) ; null si refusee.</summary>
    public int? LastInsertedIndex { get; private set; }

    public async Task<string?> InsertAsync(long mediaItemId, bool atEnd)
    {
        LastInsertedIndex = null;
        if (Engine is not { } e) return "Ce poste ne tient pas l'antenne.";
        if (EntryFactory is null) return "Insertion locale indisponible sur ce poste.";
        var entry = await EntryFactory(mediaItemId);
        if (entry is null) return $"Élément #{mediaItemId} introuvable ou fichier illisible depuis ce poste.";
        entry.Origin = Radio.Automation.EntryOrigin.Manual;
        var (verdict, _) = Radio.Automation.PlaylistEditRules.ApplyInsert(e.Playlist, entry, list =>
        {
            if (atEnd) return list.Count;
            for (int k = 0; k < list.Count; k++) if (list[k].IsPending) return k;
            return list.Count;
        }, e.EditContext());
        LastNotice = verdict.Moved;
        LastInsertedIndex = verdict.Index;
        return null;
    }

    public Task<string?> PauseAsync() { if (Transport("Pause", out var refusal) is not { } e) return refusal; e.Pause(); return Ok(); }
    public Task<string?> UnpauseAsync() { if (Transport("Unpause", out var refusal) is not { } e) return refusal; e.ResumePaused(); return Ok(); }
    public bool CanSetGain => Engine is not null;
    public Task<string?> SetGainAsync(long entryId, double gainDb)
    {
        if (Engine is not { } e) return NotHeld();
        e.SetGain(entryId, gainDb <= -60 ? 0f : (float)Math.Pow(10, gainDb / 20));
        return Ok();
    }

    public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues)
        => Engine is not { } e ? NotHeld() : Task.FromResult(e.UpdateCues(entryId, cues, cues.FadeOutMs));

    public Task<string?> ClearPlayedAsync() { if (Engine is not { } e) return NotHeld(); e.Playlist.RemovePlayed(); return Ok(); }
    public Task<string?> ClearPendingAsync() { if (Engine is not { } e) return NotHeld(); e.Playlist.ClearPending(); return Ok(); }
    public Task<string?> RemoveHourAsync(DateTime hourStartUtc)
    {
        if (Engine is not { } e) return NotHeld();
        return e.Playlist.RemovePending(x => x.LogHourUtc == hourStartUtc) > 0 ? Ok() : Task.FromResult<string?>("Aucune ligne à venir pour cette heure.");
    }

    /// <summary>Moteur du poste : la voix joue le fichier local (la prise, ou sa copie) ; refus du moteur rendu tel quel.</summary>
    public Task<string?> SetOverlayAsync(long entryId, VoiceOverlayDto? overlay, string? localFile = null)
    {
        if (Engine is not { } e) return NotHeld();
        if (overlay is not null && !string.IsNullOrEmpty(localFile) && System.IO.File.Exists(localFile)) overlay = overlay with { FilePath = localFile };
        return Task.FromResult(e.UpdateOverlay(entryId, overlay));
    }

    private static Task<string?> Ok() => Task.FromResult<string?>(null);
    private static Task<string?> NotHeld() => Task.FromResult<string?>("Ce poste ne tient pas l'antenne.");
}

/// <summary>Aiguillage : moteur local tant que le poste tient l'antenne en studio local, sinon telecommande du serveur.</summary>
public sealed class SessionAirController : IAirController
{
    private readonly ClientSession _session;
    private readonly IAirController _remote;
    private readonly IAirController _local;

    public SessionAirController(ClientSession session, IAirController remote, IAirController local) { _session = session; _remote = remote; _local = local; }

    private IAirController Target => _session.HoldsAir ? _local : _remote;

    public Task<string?> PlayNextAsync() => Target.PlayNextAsync();
    public Task<string?> FadeAsync() => Target.FadeAsync();
    public Task<string?> StopAsync() => Target.StopAsync();
    public Task<string?> StopEntryAsync(long entryId) => Target.StopEntryAsync(entryId);
    public Task<string?> FadeEntryAsync(long entryId) => Target.FadeEntryAsync(entryId);
    public Task<string?> SetModeAsync(PlayoutMode mode) => Target.SetModeAsync(mode);
    public Task<string?> MakeNextAsync(long entryId) => Target.MakeNextAsync(entryId);
    public Task<string?> MoveAsync(long entryId, int newIndex) => Target.MoveAsync(entryId, newIndex);
    public Task<string?> PlayNowAsync(long entryId) => Target.PlayNowAsync(entryId);
    public Task<string?> RecycleAsync(long entryId) => Target.RecycleAsync(entryId);
    public Task<string?> RemoveAsync(long entryId) => Target.RemoveAsync(entryId);
    public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Target.InsertAsync(mediaItemId, atEnd);
    public Task<string?> InsertAtAsync(long mediaItemId, int index) => Target.InsertAtAsync(mediaItemId, index);
    public Task<string?> PauseAsync() => Target.PauseAsync();
    public Task<string?> UnpauseAsync() => Target.UnpauseAsync();
    public bool CanSetGain => Target.CanSetGain;
    public Task<string?> SetGainAsync(long entryId, double gainDb) => Target.SetGainAsync(entryId, gainDb);
    public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => Target.SetCuesAsync(entryId, cues);
    public Task<string?> ClearPlayedAsync() => Target.ClearPlayedAsync();
    public Task<string?> LoadNextHourAsync() => _remote.LoadNextHourAsync(); // la programmation est sur le serveur, meme quand le studio tient l'antenne
    public Task<string?> LoadHourAsync(DateTime hourStartUtc, bool atCurrentTime) => _remote.LoadHourAsync(hourStartUtc, atCurrentTime);
    public Task<string?> RemoveHourAsync(DateTime hourStartUtc) => Target.RemoveHourAsync(hourStartUtc);
    public Task<string?> ClearPendingAsync() => Target.ClearPendingAsync();
    public Task<string?> SetOverlayAsync(long entryId, VoiceOverlayDto? overlay, string? localFile = null) => Target.SetOverlayAsync(entryId, overlay, localFile);
    public string? LastNotice => Target.LastNotice;
    public int? LastInsertedIndex => Target.LastInsertedIndex;
}
