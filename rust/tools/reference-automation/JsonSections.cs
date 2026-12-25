using System.Text.Json;
using Radio.Automation;
using Radio.Automation.Cartwall;
using Radio.Automation.Remote;
using Radio.Contracts;
using static Common;

/// <summary>Fichiers JSON de l'automation : ce que le C# écrit, et ce qu'il fait de fichiers abîmés, anciens ou écrits à la main (« entrée, tabulation, relecture »).</summary>
internal static class JsonSections
{
    private static readonly string[] Labels = ["", "Météo", "Jingle \"été\"", "<b>&'</b>", "C:\\son\\a.wav", "🎵", "ligne\nsuite", "\u2028é\u007f\0"];

    private static CartwallLayout Layout(Rng r)
    {
        var l = CartwallLayout.Default(r.Below(4), r.Range(1, 6), r.Range(1, 4));
        l.Mode = (CartwallMode)r.Below(2);
        l.DefaultFadeOutMs = r.Range(0, 2000);
        for (int p = 0; p < l.Pages.Count; p++)
        {
            var page = l.Pages[p];
            page.Id = "p" + p;
            if (r.One(3)) page.Name = r.Pick(Labels);
            int n = r.Below(5);
            for (int c = 0; c < n; c++)
            {
                int index = r.Below(page.Capacity + 2), dur = r.Range(0, 5000);
                string label = r.Pick(Labels);
                string? path = r.One(4) ? null : r.Pick(Labels) + ".wav";
                long? id = r.One(2) ? null : r.Range(1, 100_000);
                var cues = Cues(r, dur);
                page.Set(new CartCell(index, label, r.Pick("#7A8A99", "red"), path, id, dur, cues, r.Range(0, 900), r.One(2), Kind(r), r.One(2) ? null : r.Pick(Labels)));
            }
        }
        return l;
    }

    private static ConsoleMapping Mapping(Rng r)
    {
        var m = new ConsoleMapping { Driver = (ConsoleDriver)r.Below(2), Host = r.Pick("192.168.1.50", "", " console.lan ", "é"), Port = r.Range(0, 70_000), Framing = (ConsoleFraming)r.Below(3), CaptureEnabled = r.One(2) };
        int n = r.Below(5);
        for (int i = 0; i < n; i++) m.Rules.Add(ConsoleSections.Rule(r, "r" + r.Below(4)));
        return m;
    }

    private static readonly string[] Cartwalls =
    [
        "{}",
        "null",
        "",
        "[]",
        "{\"version\":2}",
        "{\"version\":0,\"pages\":[]}",
        "{\"Version\":1,\"MODE\":\"mix\",\"defaultFadeOutMs\":\"250\",\"pages\":[{\"id\":\"a\",\"name\":\"X\",\"columns\":99,\"rows\":-3,\"cells\":[]}]}",
        "{\"mode\":1,\"pages\":[{\"id\":\"a\",\"cells\":[{\"index\":3,\"label\":\"M\",\"color\":\"\",\"cues\":{}},{\"index\":40},{\"index\":-1},{\"index\":2,\"label\":\"L\",\"color\":\"b\",\"cues\":{\"cueInMs\":5,\"gainDb\":-1.5}}]}],\"inconnu\":{\"x\":[1,2]}}",
        "{\"mode\":\"Autre\"}",
        "{\"mode\":7,\"pages\":[]}",
        "{\"pages\":[{\"name\":\"sans identifiant\"}]}",
        "{\"pages\":[{\"id\":\"a\",\"cells\":[{\"index\":0,\"label\":\"x\",\"color\":\"#fff\",\"filePath\":\"/a.wav\",\"mediaItemId\":12,\"durationMs\":1500,\"cues\":{\"cueInMs\":0,\"cueOutMs\":1500,\"loopInMs\":3},\"fadeOutMs\":0,\"loop\":true,\"kind\":\"News\",\"mediaTitle\":\"é\",\"hasContent\":false}]}]}",
        "{\"pages\":[{\"id\":\"a\",\"cells\":[{\"index\":0,\"label\":\"\",\"color\":\"\",\"kind\":99,\"cues\":{\"gainDb\":0.1}},{\"index\":0,\"label\":\"x\",\"color\":\"\",\"kind\":\"bed\",\"cues\":{\"gainDb\":1e-3}}]}]}",
        "{\"version\":1,}",
        "{\"version\":1} suite",
        "{\"version\":1.5}",
        "// commentaire\n{\"version\":1}",
    ];

    private static readonly string[] Mappings =
    [
        "{}",
        "null",
        "",
        "{\"version\":1,\"driver\":\"DhdRm2200d\",\"host\":\"10.0.0.2\",\"port\":2200,\"framing\":\"Blocks16\",\"rules\":[{\"id\":\"a\",\"label\":\"F1\",\"onHex\":\"0A00\",\"offHex\":\"0A01\",\"channel\":1}]}",
        "{\"version\":1,\"framing\":\"Raw\",\"rules\":null,\"host\":null}",
        "{\"version\":9,\"driver\":1,\"framing\":0,\"rules\":[{\"id\":\" \",\"label\":null,\"trigger\":\"Key\",\"keyId\":291,\"action\":\"ServerTrigger\",\"serverKey\":\"on\",\"mode\":\"pulse\",\"release\":1}]}",
        "{\"rules\":[{\"id\":\"a\",\"trigger\":2,\"channel\":17,\"isEnabled\":false,\"isLearned\":true,\"extra\":null}]}",
        "{\"rules\":[{\"trigger\":\"Autre\"}]}",
        "{\"port\":\"2300\",\"captureEnabled\":true,\"storagePath\":\"/x\"}",
        "{\"port\":3e3}",
    ];

    public static void Files(Lines o)
    {
        var r = new Rng(21);
        for (int i = 0; i < 40; i++) o.Raw("cartwall\t" + Lines.Esc(Layout(r).ToJson()));
        for (int i = 0; i < 40; i++) o.Raw("console\t" + Lines.Esc(Mapping(r).ToJson()));
        foreach (var json in Cartwalls)
        {
            string back;
            try
            {
                var l = CartwallLayout.FromJson(json);
                foreach (var p in l.Pages) if (!json.Contains($"\"{p.Id}\"")) p.Id = "NOUVEAU";
                back = l.ToJson();
            }
            catch (InvalidDataException ex) { back = ex.Message; }
            catch (Exception) { back = "ERREUR"; }
            o.Raw($"lire cartwall\t{Lines.Esc(json)}\t{Lines.Esc(back)}");
        }
        foreach (var json in Mappings)
        {
            string back;
            try
            {
                var m = ConsoleMapping.Parse(json);
                foreach (var x in m.Rules) if (!json.Contains($"\"{x.Id}\"")) x.Id = "NOUVEAU";
                back = m.ToJson();
            }
            catch (Exception) { back = "ERREUR"; }
            o.Raw($"lire console\t{Lines.Esc(json)}\t{Lines.Esc(back)}");
        }
        for (int i = -2; i < 27; i++) o.Raw($"touche\t{i}\t{CartwallLayout.HotkeyFor(i) ?? "-"}");
    }

    /// <summary>Ligne de playlist : écrite pour le réseau, relue, réécrite.</summary>
    public static void Dto(Lines o)
    {
        var options = new JsonSerializerOptions(JsonSerializerDefaults.Web);
        var r = new Rng(22);
        for (int i = 0; i < 120; i++)
        {
            var e = Entry(r, r.Range(1, 1000), T0, (EntryStatus)r.Below(6));
            if (r.One(3)) e.Overlay = new VoiceOverlayDto(r.One(2) ? null : 7, "/v.wav", "voix", 5000, 100, 4000, r.Range(0, 50_000), r.Range(-60, 0) / 4.0, 200, 300, 1.5);
            if (r.One(3)) e.Duck = new VoiceDuckDto(r.Range(-60, 0) / 4.0, 100, 400);
            var dto = PlaylistDtoMapping.ToDto(e);
            var back = PlaylistDtoMapping.ToDto(PlaylistDtoMapping.FromDto(dto));
            o.Raw(JsonSerializer.Serialize(dto, options));
            o.Raw(back == dto ? "identique" : JsonSerializer.Serialize(back, options));
        }
    }
}
