using System.Linq.Expressions;
using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>
/// Emplacements voice track et voix enregistrees d'une ligne de log (complement ADR-0014 du 2026-11-02) : une seule definition pour la generation,
/// le chargement, la regeneration, la lecture des voix a preparer et l'administration web.
/// </summary>
public static class VoiceSlotColumns
{
    /// <summary>Emplacement prevu par l'horloge, vide ou rempli.</summary>
    public static bool IsVoiceSlot(this LogEntryRow r) => r.VoiceSlotMs is not null;

    /// <summary>Emplacement encore « à enregistrer » : jamais diffuse.</summary>
    public static bool IsEmptyVoiceSlot(this LogEntryRow r) => r.VoiceSlotMs is not null && r.MediaItemId is null;

    /// <summary>
    /// Voix libre : ligne voice track posee a la main (avant / apres une ligne, insertion, import), hors emplacement et hors tirage d'un creneau
    /// (un voice track tire d'une categorie « VT » par un creneau n'en est pas une).
    /// </summary>
    public static bool IsFreeVoice(this LogEntryRow r) => r.Kind == ItemKind.Voicetrack && r.VoiceSlotMs is null && r.MediaItemId is not null && r.ClockSlotId is null;

    /// <summary>La ligne porte une voix enregistree : emplacement rempli, voix libre, ou voix posee pendant elle.</summary>
    public static bool HasRecordedVoice(this LogEntryRow r) => RecordedVoiceFunc(r);

    /// <summary>Meme regle que <see cref="HasRecordedVoice"/>, traduisible en SQL (regeneration : une requete pour toute la periode).</summary>
    public static readonly Expression<Func<LogEntryRow, bool>> RecordedVoice = r =>
        (r.Kind == ItemKind.Voicetrack && r.MediaItemId != null && (r.VoiceSlotMs != null || r.ClockSlotId == null))
        || (r.OverlayFilePath != null && r.OverlayFilePath != "");

    private static readonly Func<LogEntryRow, bool> RecordedVoiceFunc = RecordedVoice.Compile();
}
