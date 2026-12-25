namespace Radio.ReferenceUi;

/// <summary>Donnees des fichiers de reference qu'un AXAML ne peut pas ecrire (<c>{x:Static r:Samples.Peaks}</c>) ; les tests de radio-ui calculent les memes.</summary>
public static class Samples
{
    /// <summary>Une minute de pics, 20 ms chacun : des passages forts et doux, trois secondes de silence, puis une fin.</summary>
    public static byte[] Peaks { get; } = MakePeaks();

    private static byte[] MakePeaks()
    {
        var peaks = new byte[3000];
        uint state = 1;
        for (int i = 0; i < peaks.Length; i++)
        {
            state = unchecked(state * 1103515245 + 12345);
            uint noise = state >> 16 & 63;
            uint level = i / 250 % 3 == 1 ? 90u : 170u;
            peaks[i] = i is >= 1400 and < 1550 ? (byte)0 : (byte)(level + noise);
        }
        return peaks;
    }
}
