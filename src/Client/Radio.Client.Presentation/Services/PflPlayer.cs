using System.IO;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Pre-ecoute (PFL) d'une ligne de playlist depuis la fenetre d'antenne, sur le bus casque : jamais a l'antenne.
/// Retourne false si le fichier n'est pas lisible depuis ce poste (le message est affiche par la vue).
/// </summary>
public interface IPflPlayer
{
    bool IsAvailable { get; }
    bool IsPlaying { get; }
    Task<bool> PlayAsync(PlaylistItemViewModel item, CancellationToken ct = default);
    void Stop();
}

/// <summary>PFL sur l'auditionneur de cue : chemin local resolu (lettre reseau ou telechargement), lecture du cue-in au cue-out.</summary>
public sealed class AuditionPflPlayer : IPflPlayer
{
    private readonly ICueAudition _audition;
    private readonly Func<long, Task<MediaCueDto?>> _cues;
    private readonly Func<PlaylistItemViewModel, Task<string?>> _resolve;

    public AuditionPflPlayer(ICueAudition audition, Func<long, Task<MediaCueDto?>> cues, Func<PlaylistItemViewModel, Task<string?>> resolve)
    {
        _audition = audition;
        _cues = cues;
        _resolve = resolve;
    }

    public bool IsAvailable => _audition.IsAvailable;
    public bool IsPlaying => _audition.IsPlaying;

    public async Task<bool> PlayAsync(PlaylistItemViewModel item, CancellationToken ct = default)
    {
        if (!_audition.IsAvailable) return false;
        MediaCueDto? cue = null;
        try { cue = await _cues(item.MediaItemId ?? item.Id); } catch (Exception) { }
        string? path = null;
        try { path = await _resolve(item); } catch (Exception) { }
        path ??= cue?.FilePath;
        if (string.IsNullOrEmpty(path) || !File.Exists(path)) return false;
        var eff = cue?.Effective;
        _audition.Play(path, eff?.CueInMs ?? 0, eff?.CueOutMs, (float)(cue?.ReplayGainDb ?? 0));
        return true;
    }

    public void Stop() => _audition.Stop();
}
