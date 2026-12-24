using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Session;

/// <summary>
/// Donnees de la station de demonstration du nouveau poste (« Radio Démo ») : neutres — produit generique, aucune station reelle, categories
/// usuelles (Nouveauté, Récurrent, Gold) — et realistes : une heure de playlist avec habillage, un ecran pub groupe a heure fixe, un flash a
/// heure souple, un voice track, un tapis et un fichier manquant. Meme principe que <see cref="DesignData"/>, mais l'element a
/// l'antenne est un titre avec du temps devant lui : l'enchainement automatique de la demonstration ne part pas des le lancement.
/// </summary>
public static class SampleStation
{
    public const string ScreenName = "Écran pub H15";

    public static void Populate(MainViewModel vm, DateTime? now = null)
    {
        var t0 = now ?? DateTime.Now;
        vm.StationName = DemoStationFactory.StationName;
        vm.HasControl = true;
        vm.Mode = PlayoutMode.Auto;
        vm.Encoders.Add(new EncoderStatusViewModel("Icecast AAC", "AAC 128k") { IsConnected = true, Listeners = 214 });
        vm.Encoders.Add(new EncoderStatusViewModel("Icecast MP3", "MP3 192k") { IsConnected = true, Listeners = 88 });
        vm.Encoders.Add(new EncoderStatusViewModel("Contribution", "Opus 256k") { IsConnected = false, IsStalled = true });

        long id = 1;
        PlaylistItemViewModel Item(ItemType type, string artist, string title, int seconds, int intro = 0, int outro = 0, string category = "")
            => new(id++, type, artist, title, TimeSpan.FromSeconds(seconds), TimeSpan.FromSeconds(intro), TimeSpan.FromSeconds(outro), category);

        var items = new List<PlaylistItemViewModel>
        {
            Item(ItemType.Jingle, "", "Radio Démo — Identifiant", 8, category: "Habillage"),
            Item(ItemType.Music, "Dua Lipa", "Houdini", 185, 12, 9, "Nouveauté"),
            Item(ItemType.Jingle, "", "Radio Démo — Virgule courte", 4, category: "Habillage"),
            Item(ItemType.Music, "The Weeknd", "Blinding Lights", 200, 27, 6, "Récurrent"),
            Item(ItemType.Music, "Angèle", "Bruxelles je t'aime", 194, 15, 12, "Gold"),
            Item(ItemType.Ad, "", "Spot Garage du centre", 30, category: "Pub"),
            Item(ItemType.Ad, "", "Spot Festival de l'été", 25, category: "Pub"),
            Item(ItemType.Ad, "", "Spot Boulangerie du marché", 20, category: "Pub"),
            Item(ItemType.News, "", "Flash info", 120, category: "Info"),
            Item(ItemType.Voicetrack, "Julie", "Voice track — après le flash", 22, category: "Voice track"),
            Item(ItemType.Music, "Stromae", "Alors on danse", 207, 20, 4, "Gold"),
            Item(ItemType.Music, "Harry Styles", "As It Was", 167, 11, 7, "Récurrent"),
            Item(ItemType.Music, "Aya Nakamura", "Djadja", 170, 14, 5, "Gold"),
            Item(ItemType.Jingle, "", "Radio Démo — Identifiant court", 4, category: "Habillage"),
            Item(ItemType.Music, "Clara Luciani", "Respire encore", 213, 18, 10, "Nouveauté"),
            Item(ItemType.Music, "Zaho de Sagazan", "La symphonie des éclairs", 231, 30, 8, "Nouveauté"),
            Item(ItemType.Bed, "", "Tapis météo 60 s", 60, category: "Tapis"),
            Item(ItemType.Music, "Daft Punk", "Get Lucky", 248, 22, 14, "Gold"),
            Item(ItemType.Music, "Eddy de Pretto", "Kid", 185, 9, 6, "Récurrent"),
            Item(ItemType.Jingle, "", "Radio Démo — Top horaire", 8, category: "Habillage"),
        };

        // Deja joues : les trois premiers, heure reelle.
        var t = t0.AddMinutes(-4).AddSeconds(-20);
        for (int i = 0; i < 3; i++)
        {
            items[i].Status = ItemStatus.Played;
            items[i].ScheduledAt = t;
            items[i].PlayedAt = t.AddSeconds(i == 1 ? 3 : 0);
            t = t.Add(items[i].Duration).AddSeconds(-3);
        }
        // Ecran pub groupe, le premier spot a heure fixe au prochain :15 ou :45 (au moins 6 min devant).
        for (int i = 5; i <= 7; i++) items[i].Screen = ScreenName;
        items[5].Timing = ItemTiming.Hard;
        var hardAt = t0.Date.AddHours(t0.Hour).AddMinutes(15);
        while (hardAt < t0.AddMinutes(6)) hardAt = hardAt.AddMinutes(30);
        items[5].ScheduledAt = hardAt;
        items[8].Timing = ItemTiming.Soft;
        items[12].Status = ItemStatus.Missing;
        // Deux heures de log dans la playlist, comme sur une antenne : l'heure en cours, puis la suivante (en-tetes d'heure).
        var utc = t0.ToUniversalTime();
        var thisHour = new DateTime(utc.Year, utc.Month, utc.Day, utc.Hour, 0, 0, DateTimeKind.Utc);
        for (int i = 0; i < items.Count; i++) items[i].LogHourUtc = i < 14 ? thisHour : thisHour.AddHours(1);
        foreach (var it in items) vm.Playlist.Add(it);

        // A l'antenne : « Blinding Lights » depuis 52 s (sur le deck A), le suivant charge sur le deck B.
        vm.LoadNextIntoFreeDeck();
        var deckA = vm.Decks[0];
        if (deckA.Item is { } onAir)
        {
            var elapsed = TimeSpan.FromSeconds(52);
            deckA.State = DeckState.Playing;
            onAir.Status = ItemStatus.Playing;
            onAir.PlayedAt = t0 - elapsed;
            onAir.ScheduledAt = t0 - elapsed - TimeSpan.FromSeconds(4);
            deckA.Position = elapsed;
            vm.Current = onAir;
            vm.Remaining = deckA.Remaining;
            vm.Offset = TimeSpan.FromSeconds(4);
        }
        vm.LoadNextIntoFreeDeck();
        vm.RecomputeBacktiming();
    }
}

/// <summary>Cartwall de la station de demonstration : deux pages 4 × 3 (habillage, pubs), sons de demonstration distribues en boucle.</summary>
public static class SampleCartwall
{
    public static Radio.Automation.Cartwall.CartwallLayout Layout(IReadOnlyList<string> files)
    {
        var layout = Radio.Automation.Cartwall.CartwallLayout.Default(2, 4, 3);
        layout.Pages[0].Name = "HABILLAGE";
        layout.Pages[1].Name = "PUBS";
        (string Label, string Color)[] imaging =
        {
            ("Identifiant", "#E8B54A"), ("Virgule été", "#E8B54A"), ("Rires", "#8E9AAF"), ("Applaudissements", "#8E9AAF"), ("Météo", "#39B8B0"), ("Trafic", "#39B8B0"),
            ("Klaxon", "#E8B54A"), ("Top horaire", "#E8B54A"), ("Tapis info", "#8E9AAF"), ("Jingle court", "#E8B54A"), ("Impact", "#B48CFF"),
        };
        for (int i = 0; i < imaging.Length; i++)
        {
            string? file = files.Count > 0 ? files[i % files.Count] : null;
            layout.Pages[0].Set(Radio.Automation.Cartwall.CartCell.Empty(i) with { Label = imaging[i].Label, Color = imaging[i].Color, FilePath = file, FadeOutMs = 300 });
        }
        for (int i = 0; i < 5; i++)
        {
            string? file = files.Count > 0 ? files[(i + 3) % files.Count] : null;
            layout.Pages[1].Set(Radio.Automation.Cartwall.CartCell.Empty(i) with { Label = $"Spot {i + 1}", Color = "#F06A9B", FilePath = file, FadeOutMs = 1000, Kind = Radio.Contracts.ItemKind.Ad });
        }
        return layout;
    }
}
