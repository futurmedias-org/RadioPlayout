using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Xunit;

namespace Radio.Client.NativeAudio.Tests;

/// <summary>Backend composite du poste Windows : miniaudio pour WASAPI, un backend dedie pour ASIO (NAudio).</summary>
public class ApiRoutingBackendTests
{
    [Fact]
    public void Each_api_opens_on_its_own_backend_and_devices_are_merged()
    {
        var wasapi = new FakeBackend("principal", new AudioDeviceInfo("{ep-1}", "Haut-parleurs", AudioApi.WasapiShared, true),
            new AudioDeviceInfo("{ep-1}", "Haut-parleurs", AudioApi.WasapiExclusive, true));
        var asio = new FakeBackend("asio", new AudioDeviceInfo("asio:Carte", "Carte", AudioApi.Asio, false));
        var routing = new ApiRoutingBackend(wasapi).Route(AudioApi.Asio, asio);

        routing.EnumerateOutputDevices().Select(d => d.Api).Should().Equal(AudioApi.WasapiShared, AudioApi.WasapiExclusive, AudioApi.Asio);
        routing.OpenOutput(new AudioOutputSettings(AudioApi.Asio, "asio:Carte", AudioFormat.Studio48, 10), new RenderProbe());
        routing.OpenOutput(new AudioOutputSettings(AudioApi.WasapiExclusive, "{ep-1}", AudioFormat.Studio48, 10), new RenderProbe());
        routing.OpenOutput(new AudioOutputSettings(AudioApi.CoreAudio, null, AudioFormat.Studio48, 10), new RenderProbe());
        asio.Opened.Should().Equal(AudioApi.Asio);
        wasapi.Opened.Should().Equal(AudioApi.WasapiExclusive, AudioApi.CoreAudio);
        routing.BackendFor(AudioApi.Asio).Should().BeSameAs(asio);
        routing.Name.Should().Contain("principal").And.Contain("asio");
    }

    [Fact]
    public void A_route_that_fails_to_enumerate_does_not_hide_the_others()
    {
        var wasapi = new FakeBackend("principal", new AudioDeviceInfo("{ep-1}", "Haut-parleurs", AudioApi.WasapiShared, true));
        var routing = new ApiRoutingBackend(wasapi).Route(AudioApi.Asio, new FakeBackend("asio"), () => throw new InvalidOperationException("aucun pilote ASIO"));
        routing.EnumerateOutputDevices().Should().ContainSingle().Which.Id.Should().Be("{ep-1}");
    }

    private sealed class FakeBackend : IAudioBackend
    {
        private readonly AudioDeviceInfo[] _devices;
        public FakeBackend(string name, params AudioDeviceInfo[] devices) { Name = name; _devices = devices; }
        public string Name { get; }
        public List<AudioApi> Opened { get; } = new();
        public IReadOnlyList<AudioDeviceInfo> EnumerateOutputDevices() => _devices;

        public IAudioOutput OpenOutput(AudioOutputSettings settings, IAudioRenderCallback callback)
        {
            Opened.Add(settings.Api);
            return new FakeOutput(settings);
        }
    }

    private sealed class FakeOutput : IAudioOutput
    {
        public FakeOutput(AudioOutputSettings s) { Format = s.Format; EffectiveApi = s.Api; }
        public AudioFormat Format { get; }
        public int BufferFrames => 480;
        public AudioApi EffectiveApi { get; }
        public string DeviceName => "factice";
        public void Start() { }
        public void Stop() { }
        public void Dispose() { }
    }
}
