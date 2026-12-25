using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Radio.Automation;
using Radio.Automation.Cartwall;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Contracts;

/// <summary>Un client.json tel quel (hexadécimal : marques d'ordre et octets abîmés compris), ce que le poste en lit et ce qu'il récrit.</summary>
internal sealed record SettingsFile(string Name, string Input, string? Saved, string? Legacy, List<string> Problems, string? UpdateUrl, bool Encrypted, bool HasServer, string? Shortcut);

internal static class Files
{
    public static RememberedSession Remembered()
        => new("https://studio.example:8443/", "élodie", "renouvellement-factice", "porteur-factice", new DateTime(2026, 12, 24, 18, 0, 0, DateTimeKind.Utc));

    // ------------------------------------------------------------------ client.json

    public static object Settings()
    {
        using var tmp = new Scratch();
        var all = new List<SettingsFile>();
        void Add(string name, byte[] input)
        {
            string path = tmp.At("client.json");
            File.Delete(path);
            File.WriteAllBytes(path, input);
            var c = ClientConfig.Load(path);
            bool named = !Encoding.UTF8.GetString(input).Contains("clientName");
            string? legacy = c.TakeLegacySessionToken();
            if (named) c.ClientName = "POSTE"; // le nom de la machine
            c.Save();
            all.Add(new SettingsFile(name, Text.Hex(input), Text.Hex(File.ReadAllBytes(path)), legacy, c.Validate().ToList(), c.EffectiveUpdateUrl, c.IsServerEncrypted, c.HasServer,
                c.Shortcuts.GetValueOrDefault("PLAYNEXT")));
        }
        void Json(string name, string json) => Add(name, Text.Utf8(json));

        Json("vide", "{}");
        Json("version_1", """{"serverUrl":"http://radio:5080","lastUser":"marc","lastStation":"RADIO1","sessionToken":"abc.def.ghi","airMode":"StudioLocal","audioDeviceId":"{0.0.0}.x","audioApi":"Asio","cacheBytes":1000}""");
        Json("version_1_audio_nul", """{"serverUrl":"http://radio:5080","audioDeviceId":null,"audioApi":null}""");
        Json("version_1_partiel", """{"configVersion":1,"audioDeviceId":"carte","air":{"deviceId":"deja"}}""");
        Json("version_0", """{"configVersion":0,"audioApi":"WasapiExclusive"}""");
        Json("version_future", """{"configVersion":9,"champInconnu":{"a":[1,2]},"audioDeviceId":"garde"}""");
        Json("casse_melangee", """{"ConfigVersion":2,"SERVERURL":"http://a","ServerUrl":"http://b","Air":{"DEVICEID":"x","LatencyMs":50}}""");
        Json("complet", """
            {"configVersion":2,"serverUrl":"https://studio.example:8443","lastUser":"élodie","lastStation":"TEST","stationOrder":["B","a","B"," ",""],"staySignedIn":true,"airMode":"StudioLocal","clientName":"Studio É <1>",
             "serverPathPrefix":"/srv/media","clientPathPrefix":"M:\\media","cacheBytes":1073741824,
             "air":{"deviceId":"a","api":"Asio","latencyMs":15,"channelOffset":2},"airB":{"deviceId":"b","api":"wasapiexclusive","latencyMs":30,"channelOffset":0},
             "pfl":{"api":"CoreAudio"},"cartwall":{"channelOffset":4},"microphone":{"deviceId":"mic","latencyMs":10,"channelCount":1,"channelOffset":1,"onAirLevelDb":-3.5},
             "voiceTracking":{"highPassHz":100.25,"gateEnabled":false,"takesDirectory":"D:\\prises"},"listenVolume":{"cuePercent":50,"mixPercent":150,"pflPercent":-3},
             "shortcuts":{"PlayNext":"F5","stop":"Ctrl+S"},"logLevel":"Debug","reduceMotion":true,
             "mainWindow":{"x":-10,"y":20,"width":1280.5,"height":720,"maximized":true},"detachedScreens":[{"key":"log","place":{"x":1,"y":2,"width":3,"height":4}}],
             "themePresets":[{"id":"t1","name":"Nuit","description":"bleu nuit","createdUtc":"2026-12-24T18:00:00Z","colors":{"AccentColor":"#112233"}}],"activeThemeId":"t1",
             "updateUrl":"https://maj.example/flux","trustedServers":[{"host":"studio.example","port":8443,"fingerprintSha256":"AB:CD","firstSeenUtc":"2026-12-24T18:00:00.123Z"}]}
            """);
        Json("blocs_nuls", """{"configVersion":2,"stationOrder":null,"air":null,"airB":null,"pfl":null,"cartwall":null,"microphone":null,"voiceTracking":null,"listenVolume":null,"shortcuts":null,"themePresets":null,"trustedServers":null}""");
        Json("nombres_en_texte", """{"configVersion":"2","cacheBytes":"5000","air":{"latencyMs":"25"},"voiceTracking":{"compressorRatio":"2.5"}}""");
        Json("commentaire", "{ // réglages\n \"serverUrl\":\"http://a\" }");
        Json("virgule_finale", "{\"serverUrl\":\"http://a\",}");
        Json("tronque", "{\"configVersion\":2,\"serverUrl\":\"http://a\",\"air\":{\"dev");
        Json("mauvais_type", """{"configVersion":2,"serverUrl":"http://a","air":"carte"}""");
        Json("nombre_trop_grand", """{"configVersion":2,"cacheBytes":99999999999999999999}""");
        Json("liste", "[]");
        Json("nul", "null");
        Json("espaces", "  \n");
        Add("fichier_vide", Array.Empty<byte>());
        Add("marque_utf8", new byte[] { 0xEF, 0xBB, 0xBF }.Concat(Text.Utf8("""{"serverUrl":"http://é"}""")).ToArray());
        Add("marque_utf16", Encoding.Unicode.GetPreamble().Concat(Encoding.Unicode.GetBytes("""{"serverUrl":"http://é"}""")).ToArray());
        Add("latin1", Encoding.Latin1.GetBytes("""{"lastUser":"élodie","serverUrl":"http://a"}"""));
        Json("adresses", """{"serverUrl":"http://a/radio?x#y","updateUrl":"/maj"}""");
        Json("adresse_ftp", """{"serverUrl":"ftp://a","updateUrl":"ftp://b/"}""");
        Json("adresse_ipv6", """{"serverUrl":"https://[::1]:8443/","trustedServers":[{"host":"[::1]","port":8443,"fingerprintSha256":"x"}]}""");
        Json("bornes", """{"serverUrl":"pas une adresse","clientName":" ","cacheBytes":1,"airMode":"Autre","air":{"api":"Rien","latencyMs":0,"channelOffset":-1},"airB":{"latencyMs":5000},"microphone":{"latencyMs":0,"channelCount":3,"channelOffset":-1,"onAirLevelDb":99},"voiceTracking":{"highPassHz":-1,"gateThresholdDbfs":5,"compressorRatio":0,"limiterCeilingDbfs":3,"makeupGainDb":99},"serverPathPrefix":"/a","logLevel":"Bavard","shortcuts":{"a":"F5","b":"F5","c":""}}""");
        Json("empreintes", $$"""{"serverUrl":"https://a","trustedServers":[{"host":"","port":0,"fingerprintSha256":"zz"},{"host":"h","port":70000,"fingerprintSha256":"{{string.Join(':', Enumerable.Repeat("0A", 32))}}"}]}""");
        return all;
    }

    // ------------------------------------------------------------------ coffre, file, journal, cartwall

    public static object Others()
    {
        using var tmp = new Scratch();
        var lines = new SortedDictionary<string, string?>(StringComparer.Ordinal);

        var vault = new SessionVault(tmp.At("session.dat"));
        lines["coffre_ecrit"] = vault.Save(Remembered()) ? File.ReadAllText(vault.Path) : null;
        lines["coffre_ecrit_sans"] = vault.Save(new RememberedSession("http://a", "u", null, null, new DateTime(2026, 1, 1, 0, 0, 0, DateTimeKind.Utc))) ? File.ReadAllText(vault.Path) : null;
        foreach (var (name, content) in VaultFiles)
        {
            File.WriteAllText(vault.Path, content);
            var s = vault.Load();
            lines["coffre_lu_" + name] = s is null ? null : $"{s.ServerUrl}|{s.Username}|{s.RenewalToken ?? "nul"}|{s.BearerToken ?? "nul"}|{s.SavedUtc:O}|{vault.Exists}|{s.IsFor("HTTP://a/")}";
        }

        var queue = new OfflineAsRunQueue(tmp.At("asrun.jsonl"));
        AsRunDto Item(string key) => new(key, 5, 1, ItemKind.Music, "Été", "A \"b\"", new DateTime(2026, 12, 24, 18, 0, 0, DateTimeKind.Utc), null, 1000, "client", "Studio", null);
        foreach (string key in new[] { "a", "b", "c" }) queue.Enqueue(Item(key));
        lines["file_ecrite"] = File.ReadAllText(tmp.At("asrun.jsonl"));
        queue.Ack(new[] { "b" });
        lines["file_accusee"] = File.ReadAllText(tmp.At("asrun.jsonl"));
        File.AppendAllText(tmp.At("asrun.jsonl"), "\n  \n{\"clientKey\":\"tron");
        lines["file_abimee"] = string.Join(',', queue.Pending().Select(p => p.ClientKey));
        queue.Ack(new[] { "a", "c" });
        lines["file_vide"] = File.Exists(tmp.At("asrun.jsonl")) ? File.ReadAllText(tmp.At("asrun.jsonl")) : "absent";

        lines["cartwall"] = CartwallLayout.Default().ToJson();
        return lines;
    }

    private static readonly (string, string)[] VaultFiles =
    {
        ("complet", """{"serverUrl":"http://a","username":"é","renewalToken":"r","bearerToken":"b","savedUtc":"2026-12-24T18:00:00Z"}"""),
        ("casse", """{"ServerUrl":"http://a","USERNAME":"u","bearertoken":"b"}"""),
        ("sans_adresse", """{"serverUrl":"","username":"u","renewalToken":"r"}"""),
        ("sans_jeton", """{"serverUrl":"http://a","username":"u"}"""),
        ("nul", "null"),
        ("abime", "{\"serverUrl\":\"htt"),
        ("vide", ""),
    };
}
