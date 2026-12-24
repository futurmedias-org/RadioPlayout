namespace Radio.Client.Presentation.ViewModels;

/// <summary>Donnees de test de la maquette (jalon 1). Remplacees par l'etat serveur au jalon 3.</summary>
public static class DesignData
{
    public static void Populate(MainViewModel vm)
    {
        vm.StationName = "RADIO DÉMO";
        vm.HasControl = true;
        vm.Mode = PlayoutMode.Auto;
        vm.Encoders.Add(new EncoderStatusViewModel("Icecast AAC", "AAC 128k") { IsConnected = true, Listeners = 214 });
        vm.Encoders.Add(new EncoderStatusViewModel("Icecast MP3", "MP3 192k") { IsConnected = true, Listeners = 88 });
        vm.Encoders.Add(new EncoderStatusViewModel("Contribution", "Opus 256k") { IsConnected = false });

        var now = DateTime.Now;
        var start = now.AddMinutes(-7);
        long id = 1;
        var items = new List<PlaylistItemViewModel>
        {
            Item(id++, ItemType.Jingle, "ID", "Radio Démo — Jingle top horaire", 8, 0, 0, "ID"),
            Item(id++, ItemType.Music, "Dua Lipa", "Houdini", 185, 12, 9, "Current"),
            Item(id++, ItemType.Music, "The Weeknd", "Blinding Lights", 200, 27, 6, "Recurrent"),
            Item(id++, ItemType.Jingle, "Sweeper", "Le son de votre été", 6, 0, 0, "Sweeper"),
            Item(id++, ItemType.Music, "Angèle", "Bruxelles je t'aime", 194, 15, 12, "Gold"),
            Item(id++, ItemType.Ad, "Pub", "Tunnel pub 09:15 — 4 spots", 118, 0, 0, "Pub"),
            Item(id++, ItemType.News, "Info", "Flash info national", 180, 0, 0, "News"),
            Item(id++, ItemType.Voicetrack, "Julie", "VT — après le flash", 22, 0, 0, "Voicetrack"),
            Item(id++, ItemType.Music, "Stromae", "Alors on danse", 207, 20, 4, "Gold"),
            Item(id++, ItemType.Music, "Harry Styles", "As It Was", 167, 11, 7, "Recurrent"),
            Item(id++, ItemType.Music, "Aya Nakamura", "Djadja", 170, 14, 5, "Gold"),
            Item(id++, ItemType.Jingle, "ID", "Radio Démo — Jingle court", 4, 0, 0, "ID"),
            Item(id++, ItemType.Music, "Clara Luciani", "Respire encore", 213, 18, 10, "Current"),
            Item(id++, ItemType.Music, "Zaho de Sagazan", "La symphonie des éclairs", 231, 30, 8, "Current"),
            Item(id++, ItemType.Bed, "Bed", "Tapis météo 60 s", 60, 0, 0, "Bed"),
            Item(id++, ItemType.Music, "Daft Punk", "Get Lucky", 248, 22, 14, "Gold"),
            Item(id++, ItemType.Music, "Eddy de Pretto", "Kid", 185, 9, 6, "Recurrent"),
            Item(id++, ItemType.Jingle, "ID", "Radio Démo — Jingle top horaire", 8, 0, 0, "ID"),
        };

        // Deja joues : les trois premiers, avec heure reelle.
        var t = start;
        for (int i = 0; i < 3; i++)
        {
            items[i].Status = ItemStatus.Played;
            items[i].ScheduledAt = t;
            items[i].PlayedAt = t.AddSeconds(i == 1 ? 4 : 0);
            t = t.Add(items[i].Duration).AddSeconds(-3);
        }
        // Le tunnel pub est a heure fixe (hard time), le flash aussi.
        items[5].Timing = ItemTiming.Hard;
        // Prochain quart d'heure :15 ou :45 strictement dans le futur (au moins 2 min).
        var hardAt = now.Date.AddHours(now.Hour).AddMinutes(15);
        while (hardAt < now.AddMinutes(2)) hardAt = hardAt.AddMinutes(30);
        items[5].ScheduledAt = hardAt;
        items[6].Timing = ItemTiming.Soft;
        // Un fichier manquant pour montrer l'alerte.
        items[10].Status = ItemStatus.Missing;

        foreach (var it in items) vm.Playlist.Add(it);


        // Etat initial : le 4e element est a l'antenne depuis 40 s, le suivant est charge.
        vm.LoadNextIntoFreeDeck();
        var deckA = vm.Decks[0];
        if (deckA.Item is not null)
        {
            deckA.State = DeckState.Playing;
            deckA.Item.Status = ItemStatus.Playing;
            var elapsed = TimeSpan.FromSeconds(Math.Min(40, deckA.Item.Duration.TotalSeconds / 2));
            deckA.Item.PlayedAt = now - elapsed;
            deckA.Item.ScheduledAt = now - elapsed - TimeSpan.FromSeconds(12);
            deckA.Position = elapsed;
            vm.Current = deckA.Item;
            vm.Remaining = deckA.Remaining;
            vm.Offset = TimeSpan.FromSeconds(12);
        }
        vm.LoadNextIntoFreeDeck();
        vm.RecomputeBacktiming();
    }

    /// <summary>Disposition de cartwall de demonstration : 2 pages 4x3, fichiers de <paramref name="files"/> distribues en boucle s'il y en a.</summary>
    public static Radio.Automation.Cartwall.CartwallLayout DemoCartwallLayout(IReadOnlyList<string> files)
    {
        var layout = Radio.Automation.Cartwall.CartwallLayout.Default(2, 4, 3);
        layout.Pages[0].Name = "JINGLES";
        layout.Pages[1].Name = "PUBS";
        string[] labels = { "ID station", "Sweeper été", "Rire", "Applaudissements", "Météo", "Trafic", "Klaxon", "Top horaire", "Bed news", "Jingle court", "Stinger" };
        string[] colors = { "#C9A227", "#C9A227", "#7A8A99", "#7A8A99", "#38B2AC", "#38B2AC", "#C9A227", "#C9A227", "#7A8A99", "#C9A227", "#C9A227" };
        for (int i = 0; i < labels.Length; i++)
        {
            string? file = files.Count > 0 ? files[i % files.Count] : null;
            layout.Pages[0].Set(Radio.Automation.Cartwall.CartCell.Empty(i) with { Label = labels[i], Color = colors[i], FilePath = file, FadeOutMs = 300 });
        }
        for (int i = 0; i < 5; i++)
        {
            string? file = files.Count > 0 ? files[(i + 3) % files.Count] : null;
            layout.Pages[1].Set(Radio.Automation.Cartwall.CartCell.Empty(i) with { Label = $"Spot {i + 1}", Color = "#D95F8B", FilePath = file, FadeOutMs = 1000, Kind = Radio.Contracts.ItemKind.Ad });
        }
        return layout;
    }

    private static PlaylistItemViewModel Item(long id, ItemType type, string artist, string title, int seconds, int intro, int outro, string category)
        => new(id, type, artist, title, TimeSpan.FromSeconds(seconds), TimeSpan.FromSeconds(intro), TimeSpan.FromSeconds(outro), category);
}
