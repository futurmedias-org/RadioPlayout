using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

public sealed class MediaCueServiceTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly long _id;

    public MediaCueServiceTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "C", Name = "Cue" };
        db.Stations.Add(st);
        db.SaveChanges();
        var m = new MediaItem
        {
            StationId = st.Id,
            Title = "Houdini",
            Artist = "Dua Lipa",
            FilePath = "/m/houdini.flac",
            FilePathHash = RadioDbContext.HashPath("/m/houdini.flac"),
            DurationMs = 185_000,
            AutoCueInMs = 120,
            AutoCueOutMs = 184_500,
            AutoSegueMs = 181_000,
            AutoOutroStartMs = 179_000,
            ReplayGainDb = -3.5,
            LoudnessLufs = -14.5,
            WaveformPeaks = new byte[] { 0, 10, 200, 255, 30 },
            WaveformMsPerColumn = 20,
            AnalyzedAt = DateTime.UtcNow,
        };
        db.MediaItems.Add(m);
        db.SaveChanges();
        _id = m.Id;
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);
    private MediaCueService Service() => new(Db);

    [Fact]
    public async Task Get_returns_auto_manual_effective_and_waveform()
    {
        var dto = await Service().GetAsync(_id);
        dto.Should().NotBeNull();
        dto!.Auto.CueInMs.Should().Be(120);
        dto.Auto.SegueMs.Should().Be(181_000);
        dto.Manual.Should().Be(ManualCuesDto.Empty with { NoIntro = false, NoOutro = false, NoSegue = false }, "rien de manuel ; « aucun » : faux (contrat 1.37)");
        dto.Effective.CueInMs.Should().Be(120);
        dto.Effective.GainDb.Should().BeApproximately(-3.5f, 1e-4f);
        dto.Waveform!.Peaks.Should().HaveCount(5);
        dto.Waveform.MsPerColumn.Should().Be(20);
        dto.LoudnessLufs.Should().Be(-14.5);
        (await Service().GetWaveformAsync(_id))!.Peaks[3].Should().Be(255);
        (await Service().GetAsync(9999)).Should().BeNull();
    }

    [Fact]
    public async Task Save_overrides_only_the_given_markers_and_null_reverts_to_auto()
    {
        var svc = Service();
        var saved = await svc.SaveAsync(_id, ManualCuesDto.Empty with { CueInMs = 0, SegueMs = 175_000, IntroEndMs = 12_000, GainOverrideDb = -1 });
        saved.Effective.CueInMs.Should().Be(0);
        saved.Effective.SegueMs.Should().Be(175_000);
        saved.Effective.IntroEndMs.Should().Be(12_000);
        saved.Effective.OutroStartMs.Should().Be(179_000, "pas de surcharge : valeur automatique");
        saved.Effective.GainDb.Should().BeApproximately(-1f, 1e-4f);

        using (var db = Db())
        {
            var m = await db.MediaItems.SingleAsync(x => x.Id == _id);
            m.CueInMs.Should().Be(0);
            m.SegueMs.Should().Be(175_000);
            m.AutoSegueMs.Should().Be(181_000, "l'automatique n'est jamais ecrase");
            m.EffectiveCues().SegueMs.Should().Be(175_000, "l'automation lit les memes valeurs effectives");
        }

        var reverted = await svc.SaveAsync(_id, ManualCuesDto.Empty);
        reverted.Effective.SegueMs.Should().Be(181_000);
        reverted.Effective.CueInMs.Should().Be(120);
        reverted.Manual.Should().Be(ManualCuesDto.Empty with { NoIntro = false, NoOutro = false, NoSegue = false });
    }

    [Fact]
    public async Task Save_rejects_inconsistent_markers_and_leaves_the_row_untouched()
    {
        var svc = Service();
        var act = () => svc.SaveAsync(_id, ManualCuesDto.Empty with { CueInMs = 100_000, CueOutMs = 90_000 });
        await act.Should().ThrowAsync<ArgumentException>().WithMessage("*cue-out*");
        var act2 = () => svc.SaveAsync(_id, ManualCuesDto.Empty with { SegueMs = 190_000 });
        await act2.Should().ThrowAsync<ArgumentException>().WithMessage("*segue*");
        var act3 = () => svc.SaveAsync(_id, ManualCuesDto.Empty with { GainOverrideDb = 40 });
        await act3.Should().ThrowAsync<ArgumentException>().WithMessage("*gain*");
        using var db = Db();
        (await db.MediaItems.SingleAsync(x => x.Id == _id)).CueInMs.Should().BeNull();
    }

    [Fact]
    public void Rules_validate_order_and_bounds()
    {
        CueRules.Validate(new CuePointsDto(0, 1000, 500, 800, 900, 0, 3000, 0), 1000).Should().BeEmpty();
        CueRules.Validate(new CuePointsDto(0, 1000, 950, null, 900, null, null, 0), 1000).Should().ContainSingle(e => e.Contains("intro"));
        CueRules.Validate(new CuePointsDto(-5, 1000, null, null, null, null, null, 0), 1000).Should().ContainSingle(e => e.Contains("negatif"));
        CueRules.Validate(new CuePointsDto(0, 5000, null, null, null, null, null, 0), 1000).Should().ContainSingle(e => e.Contains("fin du fichier"));
        CueRules.Validate(new CuePointsDto(0, 1000, null, null, null, 40_000, null, 0), 1000).Should().ContainSingle(e => e.Contains("fondu d'entree"));
    }

    [Fact]
    public async Task Extended_markers_round_trip_and_hook_falls_back_to_the_detected_one()
    {
        using (var db = Db())
        {
            var m = await db.MediaItems.SingleAsync(x => x.Id == _id);
            m.AutoHookInMs = 60_000; m.AutoHookOutMs = 70_000;
            await db.SaveChangesAsync();
        }
        var svc = Service();
        var dto = await svc.GetAsync(_id);
        dto!.Auto.HookInMs.Should().Be(60_000);
        dto.Effective.HookOutMs.Should().Be(70_000);
        dto.Effective.HookFadeMs.Should().Be(1500, "fondu par defaut du hook detecte");
        dto.Effective.AnchorMs.Should().BeNull();

        var saved = await svc.SaveAsync(_id, ManualCuesDto.Empty with { IntroEndMs = 8000, Intro2Ms = 12_000, Intro3Ms = 15_000, HookInMs = 90_000, HookOutMs = 98_000, HookFadeMs = 800, LoopInMs = 30_000, LoopOutMs = 38_000, AnchorMs = 2000 });
        saved.Effective.Intro2Ms.Should().Be(12_000);
        saved.Effective.Intro3Ms.Should().Be(15_000);
        saved.Effective.HookInMs.Should().Be(90_000);
        saved.Effective.HookFadeMs.Should().Be(800);
        saved.Effective.LoopOutMs.Should().Be(38_000);
        saved.Effective.AnchorMs.Should().Be(2000);
        using (var db = Db())
        {
            var m = await db.MediaItems.SingleAsync(x => x.Id == _id);
            m.AutoHookInMs.Should().Be(60_000, "la detection n'est jamais ecrasee");
            m.EffectiveCues().HookInMs.Should().Be(90_000, "l'automation lit la surcharge");
            m.EffectiveCues().Intro3Ms.Should().Be(15_000);
        }

        var act = () => svc.SaveAsync(_id, ManualCuesDto.Empty with { AnchorMs = 10 });
        await act.Should().ThrowAsync<ArgumentException>().WithMessage("*ancre*");
        var reverted = await svc.SaveAsync(_id, ManualCuesDto.Empty);
        reverted.Effective.HookInMs.Should().Be(60_000, "retour au hook detecte");
        reverted.Effective.LoopInMs.Should().BeNull();
    }

    [Fact]
    public async Task Get_analyzes_on_demand_when_the_waveform_is_missing_and_the_file_exists()
    {
        string present = Path.Combine(Path.GetTempPath(), "cue-ondemand-" + Guid.NewGuid() + ".wav");
        await File.WriteAllBytesAsync(present, new byte[64]);
        long withFile, withoutFile;
        try
        {
            using (var db = Db())
            {
                int st = db.Stations.First().Id;
                var a = new MediaItem { StationId = st, Title = "Import mAirList", Artist = "X", FilePath = present, FilePathHash = RadioDbContext.HashPath(present), DurationMs = 180_000, CueOutMs = 179_000, SegueMs = 175_000, SearchText = "x" };
                var b = new MediaItem { StationId = st, Title = "Fichier absent", Artist = "X", FilePath = "/nulle/part.wav", FilePathHash = RadioDbContext.HashPath("/nulle/part.wav"), DurationMs = 100_000, SearchText = "x" };
                db.MediaItems.AddRange(a, b);
                db.SaveChanges();
                withFile = a.Id; withoutFile = b.Id;
            }
            var decoders = new ToneDecoderFactory();
            var svc = new MediaCueService(Db, new Radio.Audio.Analysis.AudioAnalyzer(decoders, new Radio.Audio.AudioFormat(8000, 2)));

            var dto = (await svc.GetAsync(withFile))!;
            dto.Waveform.Should().NotBeNull("analyse a la demande a la premiere ouverture");
            dto.Waveform!.Peaks.Should().NotBeEmpty();
            dto.Effective.SegueMs.Should().Be(175_000, "les marqueurs manuels importes restent prioritaires");
            decoders.Opened.Should().Be(1);
            (await svc.GetWaveformAsync(withFile))!.Peaks.Should().NotBeEmpty();
            decoders.Opened.Should().Be(1, "une seule analyse : le resultat est en base");
            using (var db = Db()) (await db.MediaItems.SingleAsync(m => m.Id == withFile)).AnalyzedAt.Should().NotBeNull();

            (await svc.GetAsync(withoutFile))!.Waveform.Should().BeNull("fichier absent : pas d'analyse possible");
            (await new MediaCueService(Db).GetAsync(withoutFile))!.Waveform.Should().BeNull("sans analyseur : seulement ce que le scan a calcule");
            decoders.Opened.Should().Be(1);
        }
        finally { File.Delete(present); }
    }

    // ------------------------------------------------------------------ marqueur « aucun » (contrat 1.37)

    private static ManualCuesDto NoneFlags(bool intro, bool outro, bool segue) => ManualCuesDto.Empty with { NoIntro = intro, NoOutro = outro, NoSegue = segue };

    [Fact]
    public async Task None_removes_outro_and_segue_even_when_the_analysis_found_them()
    {
        var svc = Service();
        var saved = await svc.SaveAsync(_id, NoneFlags(intro: false, outro: true, segue: true));
        saved.Effective.OutroStartMs.Should().BeNull("« aucun » l'emporte sur l'analyse");
        saved.Effective.SegueMs.Should().BeNull();
        saved.Auto.OutroStartMs.Should().Be(179_000, "l'analyse reste connue : « Revenir à l'automatique » la retrouve");
        saved.Auto.SegueMs.Should().Be(181_000);
        saved.Manual.NoOutro.Should().BeTrue();
        saved.Manual.NoSegue.Should().BeTrue();
        saved.Manual.NoIntro.Should().BeFalse("un serveur 1.37 dit toujours vrai ou faux");

        using (var db = Db())
        {
            var m = await db.MediaItems.SingleAsync(x => x.Id == _id);
            m.NoOutro.Should().BeTrue();
            m.NoSegue.Should().BeTrue();
            m.OutroStartMs.Should().BeNull();
            m.AutoOutroStartMs.Should().Be(179_000, "l'automatique n'est jamais ecrase");
            var e = m.EffectiveCues();
            e.OutroStartMs.Should().BeNull("l'automation et la playlist lisent les memes valeurs effectives");
            e.SegueMs.Should().BeNull();
            MediaSearch.ToDto(m).Cues.SegueMs.Should().BeNull("la mediatheque aussi");
            Radio.Automation.AirTime.LineMs(ItemKind.Music, null, e, m.DurationMs).Should().Be(184_500 - 120, "sans enchainement, le titre passe jusqu'a sa fin");
        }

        // Page de la mediatheque (projection sans la forme d'onde, MediaSearch.PageItemsAsync) : memes valeurs effectives.
        int station;
        using (var db = Db()) station = (await db.MediaItems.SingleAsync(x => x.Id == _id)).StationId;
        var page = await new MediaLibraryService(Db).SearchAsync(new MediaSearchRequest(station, null));
        var listed = page.Items.Single(i => i.Id == _id).Cues;
        listed.SegueMs.Should().BeNull("la liste de la mediatheque lit aussi « aucun »");
        listed.OutroStartMs.Should().BeNull();

        var reread = await svc.GetAsync(_id);
        reread!.Effective.SegueMs.Should().BeNull();
        reread.Manual.NoSegue.Should().BeTrue();

        var back = await svc.SaveAsync(_id, NoneFlags(false, false, false));
        back.Effective.OutroStartMs.Should().Be(179_000, "faux : retour a l'automatique");
        back.Effective.SegueMs.Should().Be(181_000);
    }

    [Fact]
    public async Task An_older_client_that_sends_no_flag_keeps_none_and_a_manual_value_wins()
    {
        var svc = Service();
        await svc.SaveAsync(_id, NoneFlags(intro: true, outro: true, segue: true));

        // Poste de moins de 1.37 : il ne connait pas les drapeaux (null) et enregistre un autre marqueur.
        var older = await svc.SaveAsync(_id, ManualCuesDto.Empty with { CueInMs = 500 });
        older.Effective.CueInMs.Should().Be(500);
        older.Effective.OutroStartMs.Should().BeNull("un poste plus ancien n'efface pas « aucun » sans le savoir");
        older.Effective.SegueMs.Should().BeNull();
        older.Manual.NoIntro.Should().BeTrue();

        // Une valeur posee a la main l'emporte et efface le drapeau, quel que soit le poste.
        var placed = await svc.SaveAsync(_id, ManualCuesDto.Empty with { OutroStartMs = 170_000, NoOutro = true });
        placed.Effective.OutroStartMs.Should().Be(170_000);
        placed.Manual.NoOutro.Should().BeFalse("la valeur manuelle remplace « aucun »");
        placed.Effective.SegueMs.Should().BeNull("les autres drapeaux ne bougent pas");
        using var db = Db();
        (await db.MediaItems.SingleAsync(x => x.Id == _id)).NoOutro.Should().BeFalse();
    }

    [Fact]
    public async Task A_new_analysis_refreshes_the_automatic_values_but_keeps_none()
    {
        await Service().SaveAsync(_id, NoneFlags(false, true, true));
        using (var db = Db())
        {
            var m = await db.MediaItems.SingleAsync(x => x.Id == _id);
            m.AutoSegueMs = 182_000; m.AutoOutroStartMs = 178_000; // ce que ferait MediaScanner.ApplyAnalysis
            await db.SaveChangesAsync();
        }
        var dto = await Service().GetAsync(_id);
        dto!.Auto.SegueMs.Should().Be(182_000);
        dto.Effective.SegueMs.Should().BeNull("le choix de l'operateur survit a une nouvelle analyse");
        dto.Effective.OutroStartMs.Should().BeNull();
    }

    [Fact]
    public async Task An_older_sqlite_database_receives_the_columns_and_its_markers_stay_automatic()
    {
        using (var db = Db())
        {
            await db.Database.ExecuteSqlRawAsync("ALTER TABLE MediaItems DROP COLUMN NoIntro");
            await db.Database.ExecuteSqlRawAsync("ALTER TABLE MediaItems DROP COLUMN NoOutro");
            await db.Database.ExecuteSqlRawAsync("ALTER TABLE MediaItems DROP COLUMN NoSegue");
            await db.Invoking(d => d.MediaItems.ToListAsync()).Should().ThrowAsync<Exception>();
        }
        using (var db = Db()) await db.InitializeSchemaAsync();
        using (var db = Db()) await db.InitializeSchemaAsync(); // idempotent
        var dto = await Service().GetAsync(_id);
        dto!.Effective.SegueMs.Should().Be(181_000, "un element d'avant la colonne reste automatique");
        (await Service().SaveAsync(_id, NoneFlags(false, false, true))).Effective.SegueMs.Should().BeNull();
    }

    /// <summary>Decodeur synthetique : 2 s de sinusoide, quel que soit le fichier (present sur disque pour la verification d'existence).</summary>
    private sealed class ToneDecoderFactory : Radio.Audio.Decoding.IAudioDecoderFactory
    {
        public int Opened;
        public bool Supports(string path) => true;
        public Radio.Audio.Decoding.IAudioDecoder Open(string path, Radio.Audio.AudioFormat target) { Opened++; return new Tone(target); }

        private sealed class Tone : Radio.Audio.Decoding.IAudioDecoder
        {
            private readonly Radio.Audio.AudioFormat _format;
            private int _left;
            public Tone(Radio.Audio.AudioFormat format) { _format = format; _left = format.SampleRate * 2; }
            public Radio.Audio.AudioFormat Format => _format;
            public TimeSpan? TotalDuration => TimeSpan.FromSeconds(2);
            public void Seek(TimeSpan position) { }
            public int Read(Span<float> interleaved, int frames)
            {
                int n = Math.Min(frames, _left);
                for (int i = 0; i < n * _format.Channels; i++) interleaved[i] = 0.5f * MathF.Sin(i * 0.05f);
                _left -= n;
                return n;
            }
            public void Dispose() { }
        }
    }
}
