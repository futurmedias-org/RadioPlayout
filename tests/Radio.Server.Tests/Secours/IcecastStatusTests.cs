using FluentAssertions;
using Radio.Server.Core.Secours;
using Xunit;

namespace Radio.Server.Tests.Secours;

/// <summary>
/// Lecture de /status-json.xsl : les textes viennent d'un vrai Icecast 2.4.4 (capture du 2026-11-05). Le piege : une seconde apres la perte de la source, un montage avec
/// fallback-mount reparait dans la liste, sans source (source_recheck_mounts) ; la seule presence du montage ne prouve rien.
/// </summary>
public sealed class IcecastStatusTests
{
    private static readonly DateTime Now = new(2026, 11, 5, 12, 0, 0, DateTimeKind.Utc);

    private const string NoSource = """{"icestats":{"admin":"test@localhost","host":"localhost","location":"test","server_id":"Icecast 2.4.4","server_start":"Thu, 05 Nov 2026 16:44:59 +0000","server_start_iso8601":"2026-11-05T16:44:59+0000","dummy":null}}""";
    private const string OneSource = """{"icestats":{"admin":"test@localhost","host":"localhost","location":"test","server_id":"Icecast 2.4.4","server_start":"Thu, 05 Nov 2026 16:44:59 +0000","server_start_iso8601":"2026-11-05T16:44:59+0000","source":{"genre":"various","listener_peak":1,"listeners":1,"listenurl":"http://localhost:8000/radio","server_description":"Unspecified description","server_name":"Unspecified name","server_type":"audio/mpeg","stream_start":"Thu, 05 Nov 2026 16:45:14 +0000","stream_start_iso8601":"2026-11-05T16:45:14+0000","title":"BeyoncÃ© - \"Quote\" \\back & <tag> it's","dummy":null}}}""";
    private const string PhantomAfterLoss = """{"icestats":{"admin":"test@localhost","host":"localhost","location":"test","server_id":"Icecast 2.4.4","server_start":"Thu, 05 Nov 2026 16:44:59 +0000","server_start_iso8601":"2026-11-05T16:44:59+0000","source":{"listeners":0,"listenurl":"http://localhost:8000/radio","dummy":null}}}""";
    private const string Several = """{"icestats":{"server_id":"Icecast 2.4.4","source":[{"listeners":0,"listenurl":"http://radio-icecast:8000/autre","dummy":null},{"listeners":3,"listenurl":"http://radio-icecast:8000/radio","stream_start_iso8601":"2026-11-05T16:45:14+0000","dummy":null}]}}""";

    [Fact]
    public void A_mount_has_a_source_only_when_it_has_a_stream_start()
    {
        IcecastStatusSample.Parse(OneSource, Now).HasSource("/radio").Should().BeTrue();
        var phantom = IcecastStatusSample.Parse(PhantomAfterLoss, Now);
        phantom.Reachable.Should().BeTrue();
        phantom.HasSource("/radio").Should().BeFalse("le montage reparait une seconde apres la perte, servi par son repli : sa source n'est pas revenue");
    }

    [Fact]
    public void No_source_one_source_or_several_are_all_read()
    {
        var none = IcecastStatusSample.Parse(NoSource, Now);
        none.Reachable.Should().BeTrue();
        none.Sources.Should().BeEmpty();
        var several = IcecastStatusSample.Parse(Several, Now);
        several.HasSource("/radio").Should().BeTrue();
        several.HasSource("radio").Should().BeTrue("le / de tete n'a pas d'importance");
        several.HasSource("/autre").Should().BeFalse();
        several.HasSource("/rad").Should().BeFalse();
    }

    [Fact]
    public void An_unreadable_answer_says_nothing_about_the_source()
    {
        var html = IcecastStatusSample.Parse("<html>erreur</html>", Now);
        html.Reachable.Should().BeFalse("ce n'est pas une perte de source");
        IcecastStatusSample.Parse("{}", Now).Reachable.Should().BeFalse();
        IcecastStatusSample.Unreachable(Now).HasSource("/radio").Should().BeFalse();
    }
}
