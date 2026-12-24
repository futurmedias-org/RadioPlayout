using System.Collections.Concurrent;
using System.Globalization;
using System.Runtime.InteropServices;
using System.Text;
using Radio.FakeStereoTool;

// ---------------------------------------------------------------------------
// Faux stereo_tool_cmd (tests du traitement integre, ADR-0041). Meme ligne de commande que Stereo Tool 11.05 :
//   faux - - -b 32f -r 48000 [-s preset.sts] [-k "<cle>"] [-w port] [-l trames] -q
// PCM float 32 bits entrelace stereo sur stdin, traite (FakeProcessing) puis recopie sur stdout avec un retard fixe en trames (des zeros
// d'abord) : autant de trames en sortie qu'en entree, sauf remplissage. Pilotage par variables d'environnement (jamais par la ligne de
// commande, qui doit rester celle du vrai binaire) :
//   FAKE_ST_DELAY_FRAMES  retard en trames (0)            FAKE_ST_GAIN      gain applique (1)
//   FAKE_ST_DRIVE         attaque avant compresseur (1)   FAKE_ST_CLIP      ecretage dur a ce niveau (0 = aucun)
//   FAKE_ST_COMP_THRESHOLD seuil du compresseur (0 = aucun) FAKE_ST_COMP_RATIO taux (4)
//   FAKE_ST_MUTE_FRAMES   sortie muette pour les N premieres trames (balayage de calibration detruit)
//   FAKE_ST_PAD_LATE_MS   entree absente depuis ce delai : un bloc de silence est ajoute a la sortie (comportement soupconne de -l)
//   FAKE_ST_CONTROL       fichier relu toutes les 10 ms : « run » (defaut), « stall » (plus rien lu ni ecrit), « crash » (code 3)
//   FAKE_ST_ARGS_LOG      fichier ou ajouter la ligne de commande recue (une ligne, arguments separes par \u001f)
//   FAKE_ST_STARTUP_MS    attente avant le premier octet lu (demarrage lent)
// Un preset dont le contenu contient « FAIL » fait sortir le faux tout de suite (code 2, « Cannot load sts » sur stderr).
// ---------------------------------------------------------------------------

var a = args.ToList();
string? sts = Value("-s");
string? key = Value("-k");
int rate = int.TryParse(Value("-r"), NumberStyles.Integer, CultureInfo.InvariantCulture, out var r) ? r : 44100;
int block = int.TryParse(Value("-l"), NumberStyles.Integer, CultureInfo.InvariantCulture, out var l) ? Math.Clamp(l, 32, 32768) : 1024;
var settings = FakeProcessingSettings.FromEnvironment(rate, block);
string? control = Environment.GetEnvironmentVariable("FAKE_ST_CONTROL");

if (Environment.GetEnvironmentVariable("FAKE_ST_ARGS_LOG") is { Length: > 0 } argsLog)
    File.AppendAllText(argsLog, string.Join('\u001f', args) + "\n", Encoding.UTF8);
Console.Error.WriteLine($"Fake Stereo Tool 11.05 (tests) : {rate} Hz, bloc {block}, retard {settings.DelayFrames} trames, gain {settings.Gain.ToString(CultureInfo.InvariantCulture)}, licence {(key is null ? "absente" : "fournie")}");
if (!a.Contains("-b") || Value("-b") != "32f" || a.Count < 2 || a[0] != "-" || a[1] != "-")
{
    Console.Error.WriteLine("usage : faux - - -b 32f -r <hz> ...");
    return 64;
}
if (sts is not null && (!File.Exists(sts) || File.ReadAllText(sts).Contains("FAIL", StringComparison.Ordinal)))
{
    Console.Error.WriteLine($"Cannot load sts file {sts}");
    return 2;
}
if (Env("FAKE_ST_STARTUP_MS", 0) is int startup and > 0) Thread.Sleep(startup);

using var stdin = Console.OpenStandardInput();
using var stdout = Console.OpenStandardOutput();
const int channels = 2;
int frameBytes = channels * sizeof(float);
var processing = new FakeProcessing(settings, channels);
// Lecture de stdin sur son propre thread : la boucle principale peut ainsi constater qu'une entree tarde (remplissage) ou se figer (stall).
var incoming = new BlockingCollection<byte[]?>(boundedCapacity: 64);
var reader = new Thread(() =>
{
    var buf = new byte[block * frameBytes];
    int carry = 0;
    try
    {
        while (true)
        {
            int n = stdin.Read(buf, carry, buf.Length - carry);
            if (n <= 0) break;
            int total = carry + n;
            int usable = total - total % frameBytes;
            if (usable > 0) incoming.Add(buf[..usable]);
            carry = total - usable;
            if (carry > 0) Buffer.BlockCopy(buf, usable, buf, 0, carry);
        }
    }
    catch (IOException) { }
    incoming.Add(null);
})
{ IsBackground = true };
reader.Start();

var outBuffer = new float[Math.Max(block, settings.PadFrames) * channels];
string state = "run";
var lastPoll = DateTime.MinValue;
bool started = false;
while (true)
{
    if (control is not null && (DateTime.UtcNow - lastPoll).TotalMilliseconds >= 10)
    {
        lastPoll = DateTime.UtcNow;
        try { state = File.Exists(control) ? File.ReadAllText(control).Trim() : "run"; } catch (IOException) { }
    }
    if (state == "crash") { Console.Error.WriteLine("Segmentation fault (simulation)"); return 3; }
    if (state == "stall") { Thread.Sleep(10); continue; }
    int wait = settings.PadLateMs > 0 && started ? settings.PadLateMs : 10;
    if (!incoming.TryTake(out var bytes, wait))
    {
        if (settings.PadLateMs > 0 && started)
        {
            // Entree en retard : du silence est rendu a la place (des trames de plus en sortie qu'en entree).
            processing.Pad(outBuffer, settings.PadFrames);
            stdout.Write(MemoryMarshal.AsBytes(outBuffer.AsSpan(0, settings.PadFrames * channels)));
            stdout.Flush();
        }
        continue;
    }
    if (bytes is null) return 0;
    started = true;
    var samples = MemoryMarshal.Cast<byte, float>(bytes.AsSpan());
    if (outBuffer.Length < samples.Length) outBuffer = new float[samples.Length];
    processing.Process(samples, outBuffer);
    stdout.Write(MemoryMarshal.AsBytes(outBuffer.AsSpan(0, samples.Length)));
    stdout.Flush();
}

string? Value(string flag)
{
    int i = a.IndexOf(flag);
    return i >= 0 && i + 1 < a.Count ? a[i + 1] : null;
}

static int Env(string name, int fallback) => int.TryParse(Environment.GetEnvironmentVariable(name), NumberStyles.Integer, CultureInfo.InvariantCulture, out var v) ? v : fallback;
