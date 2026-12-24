using FluentAssertions;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation.Actions;

public sealed class ActionListTests
{
    private static ActionList All() => new("Tout", new PlayoutAction[]
    {
        new InsertMediaAction(12, null, InsertPosition.Top, EntryTiming.Hard, -5),
        new InsertMediaAction(null, "/srv/audio/jingle.wav", InsertPosition.End),
        new InsertFromSourceAction(4, null, 2, InsertPosition.Next, EntryTiming.Soft, 0),
        new InsertHookAction(2, InsertPosition.Next, EntryTiming.Soft, 30),
        new PlayNextAction(),
        new FadeAction(2.5),
        new StopAction(false),
        new SkipNextAction(),
        new ResumeAction(),
        new SetModeAction(PlayoutMode.Assist),
        new TriggerCartAction("JINGLES", 3),
        new StopCartsAction(),
        new LogAction("Warning", "Top horaire manqué"),
        new RunListAction("Habillage"),
    });

    [Fact]
    public void Xml_round_trips_every_action_kind()
    {
        var list = All();
        string xml = list.ToXml();
        xml.Should().StartWith("<ActionList version=\"1\" name=\"Tout\">");
        xml.Should().Contain("<InsertMedia mediaItemId=\"12\" position=\"Top\" timing=\"Hard\" offsetSeconds=\"-5\" />");
        xml.Should().Contain("<Log level=\"Warning\" message=\"Top horaire manqué\" />");
        var back = ActionList.FromXml(xml);
        back.Name.Should().Be("Tout");
        back.Actions.Should().Equal(list.Actions);
    }

    [Fact]
    public void Text_syntax_parses_aliases_quotes_and_round_trips()
    {
        var list = ActionList.ParseText("InsertMedia id=12 position=top timing=hard offset=-5; PlayNext ; SetMode mode=Auto\nLog level=Info message=\"Top de l'heure\"; InsertFromSource category=4 count=2");
        list.Actions.Should().HaveCount(5);
        list.Actions[0].Should().Be(new InsertMediaAction(12, null, InsertPosition.Top, EntryTiming.Hard, -5));
        list.Actions[2].Should().Be(new SetModeAction(PlayoutMode.Auto));
        list.Actions[3].Should().Be(new LogAction("Info", "Top de l'heure"));
        list.Actions[4].Should().Be(new InsertFromSourceAction(4, null, 2));
        string text = list.ToText();
        text.Should().Contain("Log level=Info message=\"Top de l'heure\"");
        ActionList.ParseText(text).Actions.Should().Equal(list.Actions);
        ActionList.FromXml(All().ToXml()).ToText().Should().Contain("TriggerCart page=JINGLES index=3");
    }

    [Fact]
    public void Invalid_definitions_are_refused_with_the_reason()
    {
        var unknown = () => ActionList.FromXml("<ActionList version=\"1\"><Teleport to=\"mars\" /></ActionList>");
        unknown.Should().Throw<FormatException>().WithMessage("*Action inconnue : Teleport*");
        var noTarget = () => ActionList.ParseText("InsertMedia position=Next");
        noTarget.Should().Throw<FormatException>().WithMessage("*mediaItemId ou filePath*");
        var badMode = () => ActionList.ParseText("SetMode mode=Turbo");
        badMode.Should().Throw<FormatException>().WithMessage("*Turbo*");
        var future = () => ActionList.FromXml("<ActionList version=\"7\" />");
        future.Should().Throw<FormatException>().WithMessage("*Version*");
        var badParam = () => ActionList.ParseText("PlayNext now");
        badParam.Should().Throw<FormatException>().WithMessage("*cle=valeur*");
        ActionList.FromXml("<ActionList version=\"1\" />").Actions.Should().BeEmpty();
    }
}
