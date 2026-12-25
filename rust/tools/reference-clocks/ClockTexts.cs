using Radio.Client.Presentation.ViewModels;

/// <summary>Heures tapées à la main, écritures d'une durée et contraste d'une couleur d'horloge : <c>[fonction, entrée, résultat]</c>.</summary>
internal static class ClockTexts
{
    private static readonly string?[] Times =
    {
        "", " ", "0", "12", "12:30", "1:02:30", "45s", "45S", "45 s", "2,5", "2.5", "12'30", "12'30\"", "-5", "-5s", "s", ":", "12:", ":30", "1:2:3:4", "abc", "+3", "1e2", "1e", "12: 30", " 7 : 5 ", "0.0005s",
        "0.0015s", "0.0025s", "90:00", "24:00:00", "1:90", "5m", "١٢", "0x10", ".5", "5.", "1 000", "00:00:59.9995", "1:-2",
        "6:30", "06h30", "18 h 30", "06H30", "0630", "630", "6", "24:00", "24:01", "24", "25", "25:00", "2400", "2500", "23:60", "23:5", "7h", "7:", "h30", "1h2", "12h345", "12345", "6.30", "6h30m", "00:00", "000:00",
        "007:15", "6\t:\u00a030",
    };

    private static readonly string?[] Colors =
    {
        null, "", "#4A90E2", "#4a90e2", "#E8A33D", "#6C5CE7", "#2ECC71", "#E74C3C", "#12A5A0", "#D95F8B", "#C9A227", "#7A8A99", "#8E5BD9", "#00A3E0", "#38B2AC", "#000000", "#FFFFFF", "#757575", "#767676", "#777777",
        "#FFF", "4A90E2", "#GG0000", "#4A90E2FF", "# 4A90E", "#747474", "#737373",
    };

    public static IEnumerable<object> Run()
    {
        foreach (string? text in Times)
        {
            yield return new object?[] { "depuis_le_top", text, ClockPlanner.TryParseClock(text, out int ms) ? ms : null };
            yield return new object?[] { "heure", text, ClockBranchViewModel.TryParseTime(text, out int minutes) ? minutes : null };
        }
        foreach (int ms in new[] { 0, 1, 499, 500, 999, 59_499, 59_500, 60_000, 754_321, 3_599_499, 3_599_500, 3_600_000, 36_000_000, -1, -500, -90_000, -3_600_000 })
        {
            yield return new object[] { "duree", ms, ClockPlanner.Time(ms) };
            yield return new object[] { "minutes_secondes", ms, ClockPlanner.Clock(ms) };
            yield return new object[] { "ecart", ms, ClockPlanner.Signed(ms) };
        }
        foreach (string? hex in Colors) yield return new object?[] { "texte_clair", hex, GridEditorViewModel.IsLightOn(hex) };
    }
}
