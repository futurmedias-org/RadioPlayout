using Radio.Audio.Analysis;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Forme d'onde de la voix construite en direct pendant la prise : a chaque tic d'interface, la crete lineaire du signal traite
/// (vraie crete depuis le dernier tic quand l'enregistreur la fournit, sinon la valeur instantanee) est ecrite dans autant de
/// colonnes de <see cref="MsPerColumn"/> ms que le temps ecoule, au format de la base (octet, echelle racine carree de
/// <see cref="WaveformBuilder"/>) : le moteur d'onde commun la dessine comme un fichier analyse. L'etat du gate est note par
/// colonne pour eteindre les silences. Sans dependance a un framework d'interface ; aucune allocation par tic une fois le tampon dimensionne.
/// </summary>
public sealed class VoiceLevelHistory
{
    public const int DefaultMsPerColumn = 20;

    private byte[] _peaks;
    private byte[] _gate;
    private double _filledMs;

    public VoiceLevelHistory(int msPerColumn = DefaultMsPerColumn, int initialColumns = 3000)
    {
        MsPerColumn = Math.Max(1, msPerColumn);
        _peaks = new byte[Math.Max(16, initialColumns)];
        _gate = new byte[_peaks.Length];
    }

    public int MsPerColumn { get; }
    /// <summary>Colonnes ecrites ; les tampons peuvent etre plus longs.</summary>
    public int Count { get; private set; }
    /// <summary>Pics 0..255 (echelle racine carree), Count colonnes utiles.</summary>
    public byte[] Peaks => _peaks;
    /// <summary>1 = gate ouvert (voix), 0 = ferme (silence eteint a l'ecran), Count colonnes utiles.</summary>
    public byte[] Gate => _gate;
    public int DurationMs => Count * MsPerColumn;
    /// <summary>Incremente a chaque ecriture : la vue redessine quand il change.</summary>
    public int Version { get; private set; }

    public void Reset()
    {
        Count = 0;
        _filledMs = 0;
        Version++;
    }

    /// <summary>
    /// Ajoute <paramref name="elapsedMs"/> ms de signal a la crete lineaire donnee (0..1). Les colonnes sont remplies jusqu'au
    /// temps total ecoule : un tic long ecrit plusieurs colonnes, un tic court peut n'en ecrire aucune (la crete est alors
    /// fusionnee dans la derniere colonne pour ne rien perdre).
    /// </summary>
    public void Append(double elapsedMs, float linearPeak, bool gateOpen)
    {
        if (elapsedMs < 0 || double.IsNaN(elapsedMs)) elapsedMs = 0;
        byte encoded = WaveformBuilder.Encode(float.IsFinite(linearPeak) ? Math.Clamp(linearPeak, 0f, 1f) : 0f);
        _filledMs += elapsedMs;
        int target = (int)Math.Floor(_filledMs / MsPerColumn);
        if (target <= Count)
        {
            if (Count > 0 && encoded > _peaks[Count - 1]) { _peaks[Count - 1] = encoded; Version++; }
            if (Count > 0 && gateOpen && _gate[Count - 1] == 0) { _gate[Count - 1] = 1; Version++; }
            return;
        }
        Ensure(target);
        for (int i = Count; i < target; i++) { _peaks[i] = encoded; _gate[i] = gateOpen ? (byte)1 : (byte)0; }
        Count = target;
        Version++;
    }

    /// <summary>Remplace l'onde en direct par des pics calcules sur le fichier (apres le STOP), meme pas de colonne ; le gate n'est plus dessine (le fichier fait foi).</summary>
    public void Replace(ReadOnlySpan<byte> peaks)
    {
        Ensure(peaks.Length);
        peaks.CopyTo(_peaks);
        _gate.AsSpan(0, peaks.Length).Fill(1);
        Count = peaks.Length;
        _filledMs = (double)Count * MsPerColumn;
        Version++;
    }

    /// <summary>Crete lineaire 0..1 a partir d'une valeur en dBFS (-inf = 0).</summary>
    public static float LinearFromDbfs(double dbfs) => double.IsFinite(dbfs) ? (float)Math.Clamp(Math.Pow(10, dbfs / 20), 0, 1) : 0f;

    private void Ensure(int columns)
    {
        if (columns <= _peaks.Length) return;
        int size = _peaks.Length;
        while (size < columns) size *= 2;
        Array.Resize(ref _peaks, size);
        Array.Resize(ref _gate, size);
    }
}
