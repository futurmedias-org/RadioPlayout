using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation.Actions;
using Radio.Contracts;
using Radio.Server.Core.Actions;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Actions;

/// <summary>Referentiel des evenements sur SQLite : validation, prochaine occurrence, import / export XML.</summary>
public sealed class EventServiceTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;

    public EventServiceTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => new(_options);
    private EventService Service() => new(Db);

    private static EventScheduleDto Daily(int hour, int minute, int lead = 0) => EventSchedule.DailyAt(hour, minute, leadSeconds: lead).ToDto();

    [Fact]
    public async Task Event_round_trip_with_next_occurrence_and_validation()
    {
        var svc = Service();
        var saved = await svc.SaveEventAsync(new EventDto(0, _stationId, "Flash", true, Daily(12, 0, 60), ActionList.ParseText("InsertMedia id=7 position=Top timing=Hard; PlayNext").ToXml(), null, null), "marc");
        saved.Id.Should().BeGreaterThan(0);
        saved.NextUtc.Should().NotBeNull();
        TimeZoneInfo.ConvertTimeFromUtc(saved.NextUtc!.Value, TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris")).TimeOfDay.Should().Be(TimeSpan.FromHours(12));

        // Mise a jour par nom : pas de doublon.
        await svc.SaveEventAsync(saved with { Id = 0, Schedule = Daily(13, 0), IsEnabled = false });
        var all = await svc.GetEventsAsync(_stationId);
        all.Should().ContainSingle().Which.Schedule.HoursMask.Should().Be(1 << 13);
        all[0].NextUtc.Should().BeNull("desactive");

        var badXml = () => svc.SaveEventAsync(new EventDto(0, _stationId, "Bad", true, Daily(1, 0), "<ActionList version=\"1\"><Teleport/></ActionList>", null, null));
        await badXml.Should().ThrowAsync<ArgumentException>().WithMessage("*Teleport*");
        var badMinutes = () => svc.SaveEventAsync(new EventDto(0, _stationId, "Bad", true, Daily(1, 0) with { Minutes = "0,61" }, ActionList.ParseText("PlayNext").ToXml(), null, null));
        await badMinutes.Should().ThrowAsync<FormatException>();
        var onceWithoutDate = () => svc.SaveEventAsync(new EventDto(0, _stationId, "Bad", true, new EventScheduleDto(ScheduleKind.Once, null, 0, 0, "0", 0, null, null, 0), ActionList.ParseText("PlayNext").ToXml(), null, null));
        await onceWithoutDate.Should().ThrowAsync<ArgumentException>();

        (await svc.DeleteEventAsync(_stationId, "Flash")).Should().BeTrue();
        (await svc.DeleteEventAsync(_stationId, "Flash")).Should().BeFalse();
    }

    [Fact]
    public async Task Bindings_lists_and_definitions_load_for_the_engine()
    {
        var svc = Service();
        await svc.SaveListAsync(new ActionListDto(0, _stationId, "Habillage", ActionList.ParseText("InsertMedia id=1; PlayNext").ToXml()));
        await svc.SaveBindingAsync(new TriggerBindingDto(0, _stationId, TriggerKind.Button, "TOP", "Bouton top", true, ActionList.ParseText("RunList name=Habillage").ToXml()));
        await svc.SaveBindingAsync(new TriggerBindingDto(0, _stationId, TriggerKind.ItemEnd, "News", null, true, ActionList.ParseText("SetMode mode=Auto").ToXml()));
        await svc.SaveEventAsync(new EventDto(0, _stationId, "Top", true, EventSchedule.Hourly("0").ToDto(), ActionList.ParseText("RunList name=Habillage").ToXml(), null, null));

        var defs = await svc.LoadDefinitionsAsync(_stationId);
        defs.TimeZone.Id.Should().NotBe("UTC");
        defs.Events.Should().ContainSingle().Which.Actions.Actions.Should().ContainSingle(a => a is RunListAction);
        defs.Bindings.Should().HaveCount(2);
        defs.Lists.Should().ContainSingle().Which.Name.Should().Be("Habillage");

        var emptyKey = () => svc.SaveBindingAsync(new TriggerBindingDto(0, _stationId, TriggerKind.Button, " ", null, true, ActionList.ParseText("PlayNext").ToXml()));
        await emptyKey.Should().ThrowAsync<ArgumentException>();
        var b = (await svc.GetBindingsAsync(_stationId)).First();
        (await svc.DeleteBindingAsync(_stationId, b.Id)).Should().BeTrue();
        (await svc.GetBindingsAsync(_stationId)).Should().HaveCount(1);
    }

    [Fact]
    public async Task Export_then_import_with_replace_reproduces_the_definitions_exactly()
    {
        var svc = Service();
        await svc.SaveListAsync(new ActionListDto(0, _stationId, "Habillage", ActionList.ParseText("InsertMedia id=1 timing=Soft; PlayNext").ToXml()));
        await svc.SaveBindingAsync(new TriggerBindingDto(0, _stationId, TriggerKind.Gpio, "gpi1:3:up", "Micro", true, ActionList.ParseText("Fade seconds=1.5").ToXml()));
        await svc.SaveEventAsync(new EventDto(0, _stationId, "Journal", true,
            new EventScheduleDto(ScheduleKind.Weekly, null, EventSchedule.DaysMaskOf(DayOfWeek.Monday, DayOfWeek.Friday), EventSchedule.HoursMaskOf(7, 8, 9), "0,30", 5, new DateOnly(2026, 9, 1), new DateOnly(2026, 12, 31), 90),
            ActionList.ParseText("InsertMedia id=42 position=Top timing=Hard; Log level=Warning message=\"Journal lancé\"").ToXml(), null, null));
        await svc.SaveEventAsync(new EventDto(0, _stationId, "Voeux", true, EventSchedule.Once(new DateTime(2027, 1, 1, 0, 0, 0)).ToDto(), ActionList.ParseText("InsertMedia file=/srv/audio/voeux.wav position=Top timing=Hard").ToXml(), null, null));

        string xml = await svc.ExportXmlAsync(_stationId);
        xml.Should().Contain("<RadioEvents version=\"1\" station=\"RADIO\"").And.Contain("<Event name=\"Journal\"").And.Contain("lead=\"90\"").And.Contain("<Binding kind=\"Gpio\" key=\"gpi1:3:up\"").And.Contain("<List name=\"Habillage\"");

        var before = await svc.LoadDefinitionsAsync(_stationId);
        // Import sur une station vierge : memes definitions.
        int other;
        using (var db = Db()) { var s = new Station { Code = "B", Name = "B", TimeZone = "Europe/Paris" }; db.Stations.Add(s); await db.SaveChangesAsync(); other = s.Id; }
        var (ne, nb, nl) = await svc.ImportXmlAsync(other, xml);
        (ne, nb, nl).Should().Be((2, 1, 1));
        var after = await svc.LoadDefinitionsAsync(other);
        after.Events.Select(e => (e.Name, e.Schedule, e.Actions.ToXml())).Should().BeEquivalentTo(before.Events.Select(e => (e.Name, e.Schedule, e.Actions.ToXml())));
        after.Bindings.Select(b => (b.Kind, b.Key, b.Name, b.Actions.ToXml())).Should().BeEquivalentTo(before.Bindings.Select(b => (b.Kind, b.Key, b.Name, b.Actions.ToXml())));
        after.Lists.Select(l => (l.Name, l.ToXml())).Should().BeEquivalentTo(before.Lists.Select(l => (l.Name, l.ToXml())));

        // Reimport sans replace : les evenements et listes du meme nom sont remplaces, les liaisons ajoutees (pas de cle naturelle) ; avec replace : tout est remis a plat.
        await svc.ImportXmlAsync(other, xml);
        (await svc.GetEventsAsync(other)).Should().HaveCount(2);
        (await svc.GetBindingsAsync(other)).Should().HaveCount(2);
        await svc.ImportXmlAsync(other, xml, replace: true);
        (await svc.GetBindingsAsync(other)).Should().HaveCount(1);

        var bad = () => svc.ImportXmlAsync(other, "<RadioEvents version=\"1\"><Event name=\"x\" kind=\"Daily\"><ActionList version=\"1\"><Nope/></ActionList></Event></RadioEvents>");
        await bad.Should().ThrowAsync<FormatException>();
        (await svc.GetEventsAsync(other)).Should().HaveCount(2, "import refuse = rien ne change");
    }
}
