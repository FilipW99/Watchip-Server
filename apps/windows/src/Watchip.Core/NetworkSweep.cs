using System.Net;
using System.Net.NetworkInformation;
using System.Net.Sockets;

namespace Watchip.Core;

/// <summary>
/// Finds Watchip servers that don't announce themselves, such as ones in
/// Docker with its default networking: asks every address on this
/// computer's home networks (each /24) for `/api/server` on port 8460
/// (docs/connecting.md, section 4b). Run it only while the server picker is open.
/// </summary>
public static class NetworkSweep
{
    const int AtOnce = 32;

    public static async Task Run(Connector connector, Func<Probe.Found, Task> onFound, CancellationToken ct)
    {
        var hosts = Hosts(HomeAddresses()).ToList();
        using var limit = new SemaphoreSlim(AtOnce);
        var tasks = hosts.Select(async host =>
        {
            await limit.WaitAsync(ct);
            try
            {
                var url = new Uri($"http://{host}:{Addresses.DefaultPort}");
                if (await connector.ProbeAsync(url, connector.SweepClient, ct) is Probe.Found found) await onFound(found);
            }
            catch (OperationCanceledException)
            {
            }
            finally
            {
                limit.Release();
            }
        });
        try
        {
            await Task.WhenAll(tasks);
        }
        catch (OperationCanceledException)
        {
        }
    }

    /// <summary>Every other address on the /24 of each of [own], once.</summary>
    public static IEnumerable<string> Hosts(IEnumerable<IPAddress> own)
    {
        var mine = own.Select(a => a.ToString()).ToHashSet();
        var seen = new HashSet<string>();
        foreach (var address in own)
        {
            var bytes = address.GetAddressBytes();
            for (var n = 1; n <= 254; n++)
            {
                var host = $"{bytes[0]}.{bytes[1]}.{bytes[2]}.{n}";
                if (!mine.Contains(host) && seen.Add(host)) yield return host;
            }
        }
    }

    /// <summary>
    /// This computer's IPv4 addresses on networks with a router: Wi-Fi and
    /// Ethernet, not VPN tunnels or virtual switches (Hyper-V, WSL, Docker),
    /// which have no gateway.
    /// </summary>
    public static List<IPAddress> HomeAddresses()
    {
        var result = new List<IPAddress>();
        NetworkInterface[] interfaces;
        try
        {
            interfaces = NetworkInterface.GetAllNetworkInterfaces();
        }
        catch (NetworkInformationException)
        {
            return result;
        }
        foreach (var nic in interfaces)
        {
            if (nic.OperationalStatus != OperationalStatus.Up) continue;
            if (nic.NetworkInterfaceType is NetworkInterfaceType.Loopback or NetworkInterfaceType.Tunnel or NetworkInterfaceType.Ppp) continue;
            IPInterfaceProperties properties;
            try
            {
                properties = nic.GetIPProperties();
            }
            catch (NetworkInformationException)
            {
                continue;
            }
            if (!properties.GatewayAddresses.Any(g => g.Address.AddressFamily == AddressFamily.InterNetwork && !g.Address.Equals(IPAddress.Any))) continue;
            foreach (var unicast in properties.UnicastAddresses)
            {
                var address = unicast.Address;
                if (address.AddressFamily != AddressFamily.InterNetwork || IPAddress.IsLoopback(address)) continue;
                var bytes = address.GetAddressBytes();
                if (bytes[0] == 169 && bytes[1] == 254) continue;
                // Only private networks: never sweep a public /24.
                if (!Addresses.IsLocal(address.ToString())) continue;
                result.Add(address);
            }
        }
        return result;
    }
}
