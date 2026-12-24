using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Sockets;
using System.Text;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Telechargeur Velopack du poste (ADR-0039) : telecharge un fichier, une chaine et des octets depuis un mini serveur HTTP local en passant par
/// le gestionnaire fourni (celui de la politique de certificat), avec une progression de 0 a 100 et une ecriture atomique ; une erreur HTTP
/// remonte ; SimpleWebSource de Velopack 1.2.158 accepte bien ce telechargeur.
/// </summary>
public sealed class PinnedFileDownloaderTests : IDisposable
{
    /// <summary>Serveur HTTP/1.1 minimal sur la boucle locale (TcpListener : aucune reservation d'URL, aucun droit), une reponse par connexion.</summary>
    private sealed class MiniHttpServer : IDisposable
    {
        private readonly TcpListener _listener = new(IPAddress.Loopback, 0);
        private readonly CancellationTokenSource _cts = new();
        private readonly Dictionary<string, byte[]> _files;
        private int _requests;

        public MiniHttpServer(Dictionary<string, byte[]> files)
        {
            _files = files;
            _listener.Start();
            Port = ((IPEndPoint)_listener.LocalEndpoint).Port;
            _ = Task.Run(AcceptAsync);
        }

        public int Port { get; }
        public int Requests => Volatile.Read(ref _requests);

        private async Task AcceptAsync()
        {
            while (!_cts.IsCancellationRequested)
            {
                TcpClient client;
                try { client = await _listener.AcceptTcpClientAsync(_cts.Token); }
                catch (Exception) { break; }
                _ = Task.Run(() => ServeAsync(client));
            }
        }

        private async Task ServeAsync(TcpClient client)
        {
            using (client)
            {
                try
                {
                    var stream = client.GetStream();
                    var buffer = new byte[16 * 1024];
                    int total = 0;
                    while (!Encoding.ASCII.GetString(buffer, 0, total).Contains("\r\n\r\n"))
                    {
                        int n = await stream.ReadAsync(buffer.AsMemory(total, buffer.Length - total), _cts.Token);
                        if (n <= 0) return;
                        total += n;
                    }
                    string path = Encoding.ASCII.GetString(buffer, 0, total).Split(' ')[1];
                    Interlocked.Increment(ref _requests);
                    byte[]? body = _files.GetValueOrDefault(path);
                    string head = body is null
                        ? "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        : $"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {body.Length}\r\nConnection: close\r\n\r\n";
                    await stream.WriteAsync(Encoding.ASCII.GetBytes(head), _cts.Token);
                    if (body is not null) await stream.WriteAsync(body, _cts.Token);
                    await stream.FlushAsync(_cts.Token);
                }
                catch (Exception) { /* connexion fermee par le client */ }
            }
        }

        public void Dispose()
        {
            _cts.Cancel();
            _listener.Stop();
            _cts.Dispose();
        }
    }

    /// <summary>Compte les requetes qui traversent le gestionnaire du poste : preuve que le telechargeur ne cree pas son propre HttpClientHandler.</summary>
    private sealed class CountingHandler : DelegatingHandler
    {
        public CountingHandler(HttpMessageHandler inner) : base(inner) { }
        public int Requests;
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            Interlocked.Increment(ref Requests);
            return base.SendAsync(request, ct);
        }
    }

    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-velopack-dl-" + Guid.NewGuid().ToString("N"));

    public void Dispose()
    {
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

}
