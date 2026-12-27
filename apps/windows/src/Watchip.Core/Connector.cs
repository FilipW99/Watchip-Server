using System.Net;
using System.Net.Http;
using System.Security.Authentication;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace Watchip.Core;

/// <summary>What answered at an address.</summary>
public abstract record Probe
{
    /// <summary>A Watchip server, at <see cref="Base"/> after any redirects.</summary>
    public sealed record Found(Uri Base, ServerInfo Info) : Probe
    {
        public bool TooNew => (Info.ApiVersion ?? 1) > Addresses.ApiVersion;
    }

    /// <summary>Watchip from before apps could connect (0.3.0 and older).</summary>
    public sealed record OldServer(string? Version) : Probe;

    /// <summary>Something answered, but not Watchip.</summary>
    public sealed record NotWatchip : Probe;

    /// <summary>HTTPS with a certificate this device doesn't trust.</summary>
    public sealed record Untrusted : Probe;

    public sealed record Unreachable : Probe;
}

/// <summary>The outcome of checking what the user typed.</summary>
public abstract record Connection
{
    public sealed record Ok(Probe.Found Found) : Connection;

    public sealed record Failed(string Message) : Connection;
}

/// <summary>Checks addresses with `GET /api/server` (docs/connecting.md, sections 1 and 2).</summary>
public sealed class Connector
{
    readonly HttpClient client;

    /// <summary>A shorter timeout and no redirects, for sweeping the home network.</summary>
    public HttpClient SweepClient { get; }

    public Connector(HttpMessageHandler? handler = null, HttpMessageHandler? sweepHandler = null)
    {
        client = new HttpClient(handler ?? new SocketsHttpHandler
        {
            AllowAutoRedirect = true,
            ConnectTimeout = TimeSpan.FromSeconds(5),
        }, disposeHandler: true)
        { Timeout = TimeSpan.FromSeconds(5) };
        SweepClient = new HttpClient(sweepHandler ?? new SocketsHttpHandler
        {
            AllowAutoRedirect = false,
            ConnectTimeout = TimeSpan.FromMilliseconds(1500),
        }, disposeHandler: true)
        { Timeout = TimeSpan.FromMilliseconds(1500) };
    }

    public async Task<Probe> ProbeAsync(Uri baseUrl, HttpClient? http = null, CancellationToken ct = default)
    {
        http ??= client;
        HttpResponseMessage response;
        try
        {
            response = await http.GetAsync(WatchipApi.Resolve(baseUrl, "/api/server"), ct);
        }
        catch (HttpRequestException e)
        {
            return IsUntrusted(e) ? new Probe.Untrusted() : new Probe.Unreachable();
        }
        catch (TaskCanceledException) when (!ct.IsCancellationRequested)
        {
            return new Probe.Unreachable();
        }
        using (response)
        {
            string text;
            try
            {
                text = await response.Content.ReadAsStringAsync(ct);
            }
            catch (HttpRequestException)
            {
                return new Probe.NotWatchip();
            }
            JsonObject? json;
            try
            {
                json = JsonNode.Parse(text) as JsonObject;
            }
            catch (JsonException)
            {
                json = null;
            }
            if (!response.IsSuccessStatusCode || json == null) return new Probe.NotWatchip();
            if (Str(json, "product") == "watchip")
            {
                ServerInfo? info;
                try
                {
                    info = json.Deserialize(ApiJson.Default.ServerInfo);
                }
                catch (JsonException)
                {
                    info = null;
                }
                if (info == null) return new Probe.NotWatchip();
                var final = response.RequestMessage?.RequestUri ?? WatchipApi.Resolve(baseUrl, "/api/server");
                return new Probe.Found(Addresses.BaseOf(final), info);
            }
            if (json.ContainsKey("version") && json.ContainsKey("setup_required"))
            {
                return new Probe.OldServer(Str(json, "version"));
            }
            return new Probe.NotWatchip();
        }
    }

    /// <summary>
    /// Checks every candidate for what the user typed at once, and takes the
    /// first one in order of preference that is Watchip.
    /// </summary>
    public async Task<Connection> ConnectAsync(string typed, CancellationToken ct = default)
    {
        var candidates = Addresses.Candidates(typed);
        if (candidates.Count == 0) return new Connection.Failed("That doesn't look like an address.");
        using var all = CancellationTokenSource.CreateLinkedTokenSource(ct);
        var probes = candidates.Select(c => ProbeAsync(c, null, all.Token)).ToList();
        var results = new List<Probe>();
        foreach (var probe in probes)
        {
            Probe result;
            try
            {
                result = await probe;
            }
            catch (OperationCanceledException) when (!ct.IsCancellationRequested)
            {
                result = new Probe.Unreachable();
            }
            if (result is Probe.Found found)
            {
                all.Cancel();
                return new Connection.Ok(found);
            }
            results.Add(result);
        }
        var host = candidates[0].Host;
        if (results.OfType<Probe.OldServer>().FirstOrDefault() is { } old)
            return new Connection.Failed($"This server runs Watchip {old.Version ?? "0.3.0 or older"}. Update it to use the app.");
        if (results.Any(r => r is Probe.NotWatchip))
            return new Connection.Failed($"{host} answered, but it isn't a Watchip server. Watchip uses port {Addresses.DefaultPort} unless it was changed.");
        if (results.Any(r => r is Probe.Untrusted))
            return new Connection.Failed($"{host} has a certificate this device doesn't trust.");
        return new Connection.Failed($"Couldn't reach {host}. Check the address and that Watchip is running.");
    }

    /// <summary>A saved server: its addresses in order, until one answers with the same id.</summary>
    public async Task<Probe.Found?> ReachAsync(SavedServer server, CancellationToken ct = default)
    {
        foreach (var address in server.Addresses)
        {
            if (!Uri.TryCreate(address, UriKind.Absolute, out var url)) continue;
            if (await ProbeAsync(url, null, ct) is Probe.Found found && found.Info.Id == server.Id) return found;
        }
        return null;
    }

    static string? Str(JsonObject json, string key) =>
        json[key] is JsonValue value && value.TryGetValue(out string? text) ? text : null;

    static bool IsUntrusted(Exception e)
    {
        for (Exception? cause = e; cause != null; cause = cause.InnerException)
        {
            if (cause is AuthenticationException) return true;
        }
        return false;
    }
}
