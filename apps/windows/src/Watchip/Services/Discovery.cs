using System.Net;
using Watchip.Core;
using Windows.Devices.Enumeration;

namespace Watchip;

/// <summary>
/// Finds Watchip servers on the home network while the server picker is
/// open (docs/connecting.md, section 4): DNS-SD announcements through
/// Windows' own browser, and a sweep of port 8460 on this PC's /24 for
/// servers in Docker, whose announcements don't leave the container. Every
/// find is confirmed with `GET /api/server`.
/// </summary>
public sealed class Discovery(Connector connector)
{
    // DNS-SD services, as Windows lists them (the "AssociationEndpointService" kind).
    const string Query =
        "System.Devices.AepService.ProtocolId:={4526e8c1-8aac-4153-9b16-55e86ada0e54} AND " +
        "System.Devices.Dnssd.Domain:=\"local\" AND System.Devices.Dnssd.ServiceName:=\"_watchip._tcp\"";

    static readonly string[] Properties =
    [
        "System.Devices.Dnssd.HostName",
        "System.Devices.Dnssd.PortNumber",
        "System.Devices.IpAddress",
    ];

    /// <summary>Runs until cancelled, calling <paramref name="onFound"/> (on any thread) for each server, maybe more than once.</summary>
    public async Task Run(Func<Probe.Found, Task> onFound, CancellationToken ct)
    {
        var announcements = Announcements(onFound, ct);
        var sweep = NetworkSweep.Run(connector, onFound, ct);
        await Task.WhenAll(announcements, sweep);
    }

    async Task Announcements(Func<Probe.Found, Task> onFound, CancellationToken ct)
    {
        DeviceWatcher watcher;
        try
        {
            watcher = DeviceInformation.CreateWatcher(Query, Properties, DeviceInformationKind.AssociationEndpointService);
        }
        catch (Exception e)
        {
            Log.Error("DNS-SD browsing isn't available", e);
            return;
        }
        async void Check(DeviceInformation info)
        {
            try
            {
                foreach (var url in Urls(info.Properties))
                {
                    if (await connector.ProbeAsync(url, null, ct) is Probe.Found found)
                    {
                        await onFound(found);
                        return;
                    }
                }
            }
            catch (Exception e) when (e is OperationCanceledException or HttpRequestException)
            {
            }
        }
        watcher.Added += (_, info) => Check(info);
        watcher.Updated += (_, _) => { };
        watcher.Start();
        try
        {
            await Task.Delay(Timeout.Infinite, ct);
        }
        catch (OperationCanceledException)
        {
        }
        finally
        {
            try
            {
                watcher.Stop();
            }
            catch (InvalidOperationException)
            {
            }
        }
    }

    /// <summary>The addresses an announcement gives, IPv4 first.</summary>
    static IEnumerable<Uri> Urls(IReadOnlyDictionary<string, object> properties)
    {
        if (properties.GetValueOrDefault("System.Devices.Dnssd.PortNumber") is not ushort port) yield break;
        var addresses = properties.GetValueOrDefault("System.Devices.IpAddress") as string[] ?? [];
        foreach (var text in addresses.OrderBy(a => a.Contains(':') ? 1 : 0))
        {
            if (!IPAddress.TryParse(text, out var ip)) continue;
            var host = ip.AddressFamily == System.Net.Sockets.AddressFamily.InterNetworkV6 ? $"[{ip.ToString().Split('%')[0]}]" : ip.ToString();
            yield return new Uri($"http://{host}:{port}");
        }
        if (properties.GetValueOrDefault("System.Devices.Dnssd.HostName") is string name && name.Length > 0)
            yield return new Uri($"http://{name.TrimEnd('.')}:{port}");
    }
}
