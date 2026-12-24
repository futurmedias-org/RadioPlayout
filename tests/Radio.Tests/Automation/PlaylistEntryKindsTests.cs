using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Automation;

/// <summary>Lignes speciales de playlist : « Commande », « Flux » (ADR-0030) et « extraits à venir » (ADR-0029), et leur prise en charge par le decodeur FFmpeg.</summary>
public sealed class PlaylistEntryKindsTests
{
    [Fact]
    public void Command_stream_and_hook_placeholders_are_recognised()
    {
        var c = PlaylistEntry.CommandEntry(" InsertList list=PUB15; PlayNext ", "Écran");
        c.IsCommand.Should().BeTrue();
        c.Kind.Should().Be(ItemKind.Command);
        c.CommandText.Should().Be("InsertList list=PUB15; PlayNext");
        c.AirLength.Should().Be(TimeSpan.Zero, "une commande ne prend pas de temps de backtiming");
        c.IsStream.Should().BeFalse();

        var s = PlaylistEntry.StreamEntry("http://icecast.local:8000/live", "Direct", 1_800_000);
        s.IsStream.Should().BeTrue();
        s.Kind.Should().Be(ItemKind.Stream);
        s.AirLength.Should().Be(TimeSpan.FromMinutes(30), "duree nominale : le flux s'arrete plus tot s'il tombe");
        s.IsCommand.Should().BeFalse();

        new PlaylistEntry { FilePath = "https://x/y" }.IsStream.Should().BeTrue("le schema suffit, meme sans type");
        new PlaylistEntry { FilePath = "command:PlayNext" }.IsCommand.Should().BeTrue();
        PlaylistEntry.IsUrlPath(@"C:\a.wav").Should().BeFalse();
        PlaylistEntry.IsUrlPath("icecast://user:pass@host:8000/mount").Should().BeTrue();

        var h = PlaylistEntry.HookPlaceholder(4);
        h.HookCount.Should().Be(4);
        h.IsHookPlaceholder.Should().BeTrue();
        h.IsCommand.Should().BeFalse();
        h.IsStream.Should().BeFalse();
    }

    [Theory]
    [InlineData("http://stream.example/live")]
    [InlineData("https://x/y.mp3")]
    [InlineData("icecast://user:pass@host:8000/mount")]
    [InlineData("srt://host:9000")]
    public void Ffmpeg_factory_accepts_urls_without_touching_the_file_system(string url)
    {
        var f = new FfmpegDecoderFactory("ffmpeg-inexistant");
        FfmpegDecoderFactory.IsUrl(url).Should().BeTrue();
        f.Supports(url).Should().BeTrue();
        var d = f.Open(url, new AudioFormat(48000, 2)); // FFmpeg ne demarre qu'a la premiere lecture
        d.Should().NotBeNull();
        FfmpegDecoderFactory.IsUrl(@"C:\audio\x.mp3").Should().BeFalse();
        var act = () => f.Open(@"C:\nope\missing.mp3", new AudioFormat(48000, 2));
        act.Should().Throw<FileNotFoundException>();
    }
}
