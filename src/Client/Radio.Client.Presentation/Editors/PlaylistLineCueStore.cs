using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Editors;

/// <summary>
/// Reperes d'une ligne de la playlist, pour l'editeur de cue ouvert depuis l'Antenne (Ctrl+E) : la forme d'onde, la duree et les
/// marqueurs automatiques viennent de l'element ; les marqueurs affiches sont ceux que la ligne joue (<see cref="PlaylistItemViewModel.Cues"/>, a
/// defaut ceux de l'element). Enregistrer ecrit la ligne seule, par la commande d'antenne SetCues (<see cref="MainViewModel.ApplyLineCuesAsync"/>) ;
/// la fiche de la mediatheque (PUT /api/media/{id}/cues) n'est ecrite que si <see cref="AlsoSaveToLibrary"/> est coche.
/// <para>La cle des appels de l'editeur est l'identifiant de la ligne.</para>
/// </summary>
public sealed class PlaylistLineCueStore : ICueStore
{
    private readonly MainViewModel _main;
    private readonly ICueStore _lineMedia;
    private readonly ICueStore _library;
    private MediaCueDto? _media;

    /// <param name="lineMedia">Marqueurs de l'element d'une ligne (cle <c>MediaItemId ?? Id</c>, <see cref="Session.StationSession.Cues"/>).</param>
    /// <param name="library">Marqueurs de la mediatheque (cle : identifiant de media, <see cref="Session.StationSession.MediaCues"/>).</param>
    public PlaylistLineCueStore(MainViewModel main, PlaylistItemViewModel line, ICueStore lineMedia, ICueStore library)
    {
        _main = main;
        Line = line;
        _lineMedia = lineMedia;
        _library = library;
    }

    public PlaylistItemViewModel Line { get; }

    /// <summary>La ligne vient d'un element de la mediatheque : ses reperes peuvent aussi y etre enregistres.</summary>
    public bool CanSaveToLibrary => Line.MediaItemId is not null;

    /// <summary>« Enregistrer aussi dans la médiathèque » : decoche par defaut, la fiche de l'element ne change que sur demande.</summary>
    public bool AlsoSaveToLibrary { get; set; }

    public async Task<MediaCueDto?> GetAsync(long lineId, CancellationToken ct = default)
    {
        // Une ligne issue de la mediatheque se lit par son media (relie a un serveur, les deux magasins n'en font qu'un) ; une ligne de la
        // demonstration sans media, par son identifiant de ligne.
        var dto = Line.MediaItemId is { } mediaId ? await _library.GetAsync(mediaId, ct) : null;
        dto ??= await _lineMedia.GetAsync(Line.MediaItemId ?? Line.Id, ct);
        if (dto is null) return null;
        _media = dto;
        return ForLine(dto, Line.Cues ?? dto.Effective);
    }

    /// <summary>
    /// « Aucun » : la ligne seule le recoit toujours (ses reperes sont des valeurs), mais « Enregistrer aussi dans la médiathèque » peut se cocher apres
    /// coup : on suit la mediatheque d'une ligne qui en vient, pour ne jamais ecrire dans la fiche un « aucun » que le serveur ignorerait.
    /// </summary>
    public string? NoneUnavailableReason => CanSaveToLibrary ? _library.NoneUnavailableReason : null;

    public async Task<MediaCueDto> SaveAsync(long lineId, ManualCuesDto manual, CancellationToken ct = default)
    {
        if (_media is null) await GetAsync(lineId, ct);
        var media = _media ?? throw new InvalidOperationException("élément de la ligne introuvable");
        var effective = LineEffective(media, manual, Line.Cues ?? media.Effective);
        var errors = CueRules.Validate(effective, media.DurationMs);
        if (errors.Count > 0) throw new ArgumentException(string.Join(" ", errors));
        // La ligne d'abord : un refus (ligne partie, droit manquant) n'ecrit rien dans la mediatheque.
        if (await _main.ApplyLineCuesAsync(Line.Id, effective, "Repères") is { } refusal) throw new InvalidOperationException(refusal);
        if (AlsoSaveToLibrary && Line.MediaItemId is { } mediaId)
        {
            try
            {
                var saved = await _library.SaveAsync(mediaId, manual, ct);
                _media = saved;
                _main.LastInfo = "Repères appliqués à la playlist et enregistrés dans la médiathèque";
            }
            catch (Exception ex) when (ex is not OperationCanceledException)
            {
                throw new InvalidOperationException("repères appliqués à la ligne, mais pas à la médiathèque : " + ex.Message, ex);
            }
        }
        return ForLine(media, effective) with { Manual = manual };
    }

    /// <summary>
    /// Reperes a envoyer a la ligne : la regle d'effectivite, sauf pour la fin d'intro, l'outro et l'enchainement que l'operateur n'a pas touches (ni
    /// valeur, ni « aucun », ni retour a l'automatique : drapeau null) : la ligne garde les siens. Sans cela, une ligne sans enchainement le
    /// recevait de l'analyse des qu'on retouchait son debut.
    /// </summary>
    internal static CuePointsDto LineEffective(MediaCueDto media, ManualCuesDto manual, CuePointsDto line)
    {
        var e = CueRules.Effective(media.Auto, manual, media.DurationMs);
        return e with
        {
            IntroEndMs = manual.IntroEndMs is null && manual.NoIntro is null ? line.IntroEndMs : e.IntroEndMs,
            OutroStartMs = manual.OutroStartMs is null && manual.NoOutro is null ? line.OutroStartMs : e.OutroStartMs,
            SegueMs = manual.SegueMs is null && manual.NoSegue is null ? line.SegueMs : e.SegueMs,
        };
    }

    /// <summary>L'element vu par la ligne : ses marqueurs effectifs ; manuel = ce qui differe de l'element, en plus de ses propres surcharges.</summary>
    private MediaCueDto ForLine(MediaCueDto media, CuePointsDto line)
    {
        var e = media.Effective;
        var m = media.Manual;
        static T? Pick<T>(T? lineValue, T? mediaValue, T? manual) where T : struct => !Nullable.Equals(lineValue, mediaValue) ? lineValue : manual;
        // « Aucun » vient de la fiche seule : une ligne a qui il manque un marqueur que la fiche donne s'affiche « non posé », jamais « supprimé », et
        // rien n'ecrit « aucun » dans la fiche sans que l'operateur l'ait demande.
        static bool? None(int? lineValue, bool? mediaNone) => mediaNone is null ? null : lineValue is null && mediaNone == true;
        var manual = new ManualCuesDto(
            line.CueInMs != e.CueInMs ? line.CueInMs : m.CueInMs,
            Pick(line.CueOutMs, e.CueOutMs, m.CueOutMs),
            Pick(line.IntroEndMs, e.IntroEndMs, m.IntroEndMs),
            Pick(line.OutroStartMs, e.OutroStartMs, m.OutroStartMs),
            Pick(line.SegueMs, e.SegueMs, m.SegueMs),
            Pick(line.FadeInMs, e.FadeInMs, m.FadeInMs),
            Pick(line.FadeOutMs, e.FadeOutMs, m.FadeOutMs),
            Math.Abs(line.GainDb - e.GainDb) > 0.001f ? line.GainDb : m.GainOverrideDb,
            Pick(line.Intro2Ms, e.Intro2Ms, m.Intro2Ms),
            Pick(line.Intro3Ms, e.Intro3Ms, m.Intro3Ms),
            Pick(line.HookInMs, e.HookInMs, m.HookInMs),
            Pick(line.HookFadeMs, e.HookFadeMs, m.HookFadeMs),
            Pick(line.HookOutMs, e.HookOutMs, m.HookOutMs),
            Pick(line.LoopInMs, e.LoopInMs, m.LoopInMs),
            Pick(line.LoopOutMs, e.LoopOutMs, m.LoopOutMs),
            Pick(line.AnchorMs, e.AnchorMs, m.AnchorMs),
            // « Aucun » (contrat 1.37) : celui de la fiche, quand la ligne n'a pas non plus le marqueur.
            None(line.IntroEndMs, m.NoIntro), None(line.OutroStartMs, m.NoOutro), None(line.SegueMs, m.NoSegue));
        return media with { MediaItemId = Line.Id, Manual = manual, Effective = line };
    }
}
