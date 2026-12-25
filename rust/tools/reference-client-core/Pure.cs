using System.Globalization;
using System.Text.Json;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Contracts;

/// <summary>Fonctions sans état : chaque ligne donne une entrée et ce que le C# en fait.</summary>
internal static class Pure
{
    private static string S(FormattableString s) => s.ToString(CultureInfo.InvariantCulture);

    public static object Run()
    {
        var all = new SortedDictionary<string, SortedDictionary<string, string?>>(StringComparer.Ordinal);
        SortedDictionary<string, string?> Section(string name) => all[name] = new SortedDictionary<string, string?>(StringComparer.Ordinal);

        var updates = Section("adresse_mise_a_jour");
        foreach (string server in new[] { "", "http://a", "https://a:8443/", "http://a/radio", "http://a/radio/?x=1#y", "http://É.example", "HTTP://MAJ.Example:80", "a:5080", "ftp://a", "http:/a", "http://[::1]:5080", " http://a ", "http://a b", "http://" })
            foreach (string update in new[] { "", " ", "https://maj.example/flux", "https://maj.example/flux/", "/maj", "http://m?x=1" })
                updates[$"{update}|{server}"] = ClientConfig.DeriveUpdateUrl(update, server);

        var fingerprints = Section("empreinte");
        foreach (string f in new[] { "", "ab cd", "ab:cd:ef", "AB-CD", "abc", "zz", " a b : c ", string.Concat(Enumerable.Repeat("0a", 32)), string.Join(':', Enumerable.Repeat("0a", 32)) })
        {
            string n = ClientConfig.NormalizeFingerprint(f);
            fingerprints[f] = $"{n} {ClientConfig.IsFingerprint(n)} {ClientConfig.IsFingerprint(f)}";
        }

        var paths = Section("chemins");
        foreach (var map in new[] { new PathMapping("/srv/media", "M:\\media"), new PathMapping("/srv/media/", "M:\\"), new PathMapping("\\\\srv\\É", "/Volumes/e/"), new PathMapping("", "X:") })
            foreach (string p in new[] { "/srv/media/a/b.wav", "/SRV/Media/a b.wav", "/srv/mediatheque/a.wav", "/autre/a.wav", "\\\\SRV\\é\\x\\y.wav", "/srv/media", "" })
                paths[$"{map.ServerPrefix}|{map.ClientPrefix}|{p}"] = map.Map(p);

        var cache = Section("cache");
        using (var tmp = new Scratch())
        {
            var c = new LocalMediaCache(tmp.Dir, 0);
            foreach (string p in new[] { "/srv/A.WAV", "/srv/a.wav", "/srv/ÉTÉ.Mp3", "/srv/sans", "/srv/.cache", "/srv/a.b/c", "/srv/fin.", "/srv/İSTANBUL.wav", "/srv/ΟΔΟΣ.wav", "/srv/ẞ.wav", "" })
                cache[p] = Path.GetFileName(c.LocalPathFor(p));
        }

        var themes = Section("themes");
        foreach (string d in new[] { "bleu", "bleu nuit", "marine doré", "Vert SAPIN clair", "rose", "gris", "orange très sombre", "émeraude", "emeraude et violet", "noir", "rien de connu", "", "un thème cyan, ambiance néon", "jaune pâle", "bordeaux profond avec du doré", "turquoise clair", "rouge vif", "mauve", "bleus" })
            themes[d] = ThemeComposer.Compose(d) is { } t ? t.Name + " " + string.Join(' ', t.Colors.OrderBy(c => c.Key, StringComparer.Ordinal).Select(c => c.Key + "=" + c.Value)) : null;

        var tokens = Section("jeton");
        foreach (string payload in new[] { """{"iat":1798200000,"exp":1798243200}""", """{"exp":1798243200.5}""", """{"exp":"1798243200"}""", "[]", "{}", """{"iat":-1,"exp":99999999999999}""", "pas du json" })
        {
            string t = "a." + Convert.ToBase64String(Text.Utf8(payload)).TrimEnd('=').Replace('+', '-').Replace('/', '_') + ".b";
            var (iat, exp) = TokenTimes.Read(t);
            tokens[t] = S($"{iat:O} {exp:O}");
        }
        foreach (string t in new[] { "", "a.b", "a.%%%.c", "a.YQ.c.d" }) tokens[t] = S($"{TokenTimes.Read(t).IssuedUtc:O} {TokenTimes.Read(t).ExpiresUtc:O}");

        var renewal = Section("renouvellement");
        foreach (double minutes in new[] { -5, 0, 0.5, 1, 10, 45, 60, 61, 90, 91, 720, 10080 }) renewal[S($"seuil {minutes}")] = TokenRenewer.Threshold(TimeSpan.FromMinutes(minutes)).Ticks.ToString(CultureInfo.InvariantCulture);
        foreach (int failures in new[] { 0, 1, 2, 3, 4, 5, 6, 20 }) renewal[$"recul {failures}"] = TokenRenewer.RetryDelay(failures).TotalSeconds.ToString(CultureInfo.InvariantCulture);

        var sockets = Section("socket");
        foreach (string b in new[] { "http://127.0.0.1:5080", "https://studio.example", "https://studio.example:8443/radio/", "http://[::1]:5080/" })
            foreach (string code in new[] { "TEST", "Radio 1", "é/x?y#z" })
            {
                using var api = new ApiClient(new Uri(b));
                sockets[b + "|" + code] = api.WebSocketUri(code).AbsoluteUri;
            }

        var users = Section("comptes");
        foreach (string u in new[] { "", " ab ", "abc", "élo", "a b c", "a.b-c_d", new string('x', 33), "abc\n" }) users["nom " + u] = UserAdminRules.UsernameError(u);
        foreach (string p in new[] { "", "court", "12345678", "ééééééé" }) users["passe " + p] = $"{UserAdminRules.PasswordError(p, true)}|{UserAdminRules.PasswordError(p, false)}";
        users["stations"] = string.Join(',', UserAdminRules.NormalizeStations(new[] { " a ", "B", "b", "", "é" }));

        var order = Section("ordre");
        string[] codes = { "RADIO2", "alpha", "Beta", "RADIO1", "été" };
        foreach (string preferred in new[] { "", "RADIO1", "radio1,BETA", "inconnu,été,radio1", "beta,beta" })
        {
            var p = preferred.Length == 0 ? Array.Empty<string>() : preferred.Split(',');
            order["tri " + preferred] = string.Join(',', StationOrdering.Sort(codes, c => c, p));
            order["fusion " + preferred] = string.Join(',', StationOrdering.Merge(codes, p));
        }
        order["propre"] = string.Join(',', StationOrdering.Clean(new[] { " a ", "A", "", "b" }));

        var volumes = Section("volume");
        foreach (int percent in new[] { -5, 0, 1, 33, 50, 99, 100, 120 }) volumes[percent.ToString(CultureInfo.InvariantCulture)] = S($"{BitConverter.SingleToUInt32Bits(ListenVolumes.ToLinear(percent)):X8} {ListenVolumes.ToDb(percent):R}");
        var stage = new ListenVolumeStage();
        stage.Prepare(new Radio.Audio.AudioFormat(48000, 2));
        for (int block = 0; block < 4; block++)
        {
            stage.TargetGain = new[] { 1f, 0.25f, float.NaN, 0f }[block];
            var samples = Enumerable.Range(0, 1024).Select(i => MathF.Sin(i * 0.1f) * (i % 2 == 0 ? 0.5f : -1.2f)).ToArray();
            stage.Process(samples, 512);
            uint hash = 2166136261;
            foreach (float v in samples) hash = (hash ^ BitConverter.SingleToUInt32Bits(v)) * 16777619;
            volumes[$"bloc {block}"] = S($"{hash:X8} {stage.CurrentGain:R} {stage.InputPeak.Left:R} {stage.InputPeak.Right:R}");
        }

        var waves = Section("ondes");
        foreach (var (name, bytes) in Waves())
        {
            string result;
            try
            {
                var w = WavPeakReader.Read(new MemoryStream(bytes));
                result = w is null ? "nul" : $"{w.DurationMs} {w.MsPerColumn} {Convert.ToHexString(w.Peaks)}";
            }
            catch (Exception ex) { result = ex.GetType().Name; }
            waves[name + "|" + Convert.ToHexString(bytes)] = result;
        }

        var clocks = Section("api_audio");
        foreach (string v in new[] { "", "WasapiShared", "wasapiexclusive", "ASIO", "CoreAudio", "Null", "0", "2", "99", " Asio " })
            foreach (bool mac in new[] { false, true }) clocks[$"{v}|{mac}"] = AudioApiPolicy.Resolve(v, mac).ToString();
        return all;
    }

    private static IEnumerable<(string, byte[])> Waves()
    {
        static byte[] Wav(ushort tag, ushort channels, int rate, ushort bits, byte[] data, uint? size = null, byte[]? before = null, int fmtSize = 16)
        {
            var ms = new MemoryStream();
            var w = new BinaryWriter(ms);
            w.Write("RIFF"u8); w.Write(36 + data.Length); w.Write("WAVE"u8);
            if (before is not null) w.Write(before);
            w.Write("fmt "u8); w.Write(fmtSize);
            var fmt = new MemoryStream();
            var f = new BinaryWriter(fmt);
            f.Write(tag); f.Write(channels); f.Write(rate); f.Write(rate * channels * bits / 8); f.Write((ushort)(channels * bits / 8)); f.Write(bits);
            f.Write((ushort)22); f.Write(bits); f.Write(3); f.Write((ushort)1); f.Write(new byte[14]);
            w.Write(fmt.ToArray(), 0, fmtSize);
            w.Write("data"u8); w.Write(size ?? (uint)data.Length); w.Write(data);
            return ms.ToArray();
        }
        var pcm16 = Enumerable.Range(0, 160).SelectMany(i => BitConverter.GetBytes((short)(i * 200 - 16000))).ToArray();
        var pcm24 = Enumerable.Range(0, 90).SelectMany(i => new[] { (byte)i, (byte)(i * 3), (byte)(i * 5) }).ToArray();
        var pcm32 = Enumerable.Range(0, 80).SelectMany(i => BitConverter.GetBytes(i * 20000000 - 800000000)).ToArray();
        var floats = Enumerable.Range(0, 80).SelectMany(i => BitConverter.GetBytes((i - 40) / 41f)).ToArray();
        yield return ("pcm16", Wav(1, 1, 1000, 16, pcm16));
        yield return ("pcm16_stereo", Wav(1, 2, 1000, 16, pcm16));
        yield return ("pcm24", Wav(1, 1, 1000, 24, pcm24));
        yield return ("pcm32", Wav(1, 1, 1000, 32, pcm32));
        yield return ("flottant", Wav(3, 1, 1000, 32, floats));
        yield return ("extensible", Wav(0xFFFE, 1, 1000, 16, pcm16, fmtSize: 40));
        yield return ("sans_taille", Wav(1, 1, 1000, 16, pcm16, 0));
        yield return ("taille_max", Wav(1, 1, 1000, 16, pcm16, uint.MaxValue));
        yield return ("taille_courte", Wav(1, 1, 1000, 16, pcm16, 100));
        yield return ("reste", Wav(1, 1, 1000, 16, pcm16[..101]));
        yield return ("bloc_avant", Wav(1, 1, 1000, 16, pcm16, before: new byte[] { (byte)'L', (byte)'I', (byte)'S', (byte)'T', 3, 0, 0, 0, 1, 2, 3, 0 }));
        yield return ("huit_bits", Wav(1, 1, 1000, 8, pcm16));
        yield return ("mp3", Wav(0x55, 1, 1000, 16, pcm16));
        yield return ("sans_canal", Wav(1, 0, 1000, 16, pcm16));
        yield return ("debit_negatif", Wav(1, 1, -5, 16, pcm16));
        yield return ("format_court", Wav(1, 1, 1000, 16, pcm16, fmtSize: 14));
        yield return ("pas_riff", Text.Utf8("RIFX0000WAVE"));
        yield return ("tronque", Text.Utf8("RIFF0000WAVEfmt "));
    }
}
