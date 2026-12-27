// Turning what the user typed into server addresses to try, as described in
// docs/connecting.md (section 2), and telling home addresses from public ones.

using System.Globalization;
using System.Text.RegularExpressions;

namespace Watchip.Core;

public static partial class Addresses
{
    /// <summary>The port Watchip listens on unless it was changed.</summary>
    public const int DefaultPort = 8460;

    /// <summary>The newest `api_version` this app knows how to use.</summary>
    public const int ApiVersion = 1;

    [GeneratedRegex(@"^([a-zA-Z][a-zA-Z0-9+.-]*)://")]
    private static partial Regex SchemeRegex();

    [GeneratedRegex(@"^(\[[^\]]+\]|[^:\[\]]+):\d+$")]
    private static partial Regex PortRegex();

    /// <summary>
    /// The base URLs to try for what the user typed, best first: only the
    /// given scheme when there is one; otherwise https before http, and
    /// without a port https on 443, then Watchip's own port, then plain http.
    /// Empty when it can't be an address.
    /// </summary>
    public static List<Uri> Candidates(string typed)
    {
        var input = typed.Trim().TrimEnd('/');
        if (input.Length == 0 || input.Any(char.IsWhiteSpace)) return [];
        var scheme = SchemeRegex().Match(input);
        if (scheme.Success)
        {
            var name = scheme.Groups[1].Value.ToLowerInvariant();
            if (name is not ("http" or "https")) return [];
            return Base(input) is { } only ? [only] : [];
        }
        var slash = input.IndexOf('/');
        var authority = slash >= 0 ? input[..slash] : input;
        var path = slash >= 0 ? input[slash..] : "";
        if (authority.Length == 0 || authority.Contains('@')) return [];
        // A bare IPv6 address (more than one colon, no brackets) has no port.
        if (!authority.StartsWith('[') && authority.Count(c => c == ':') > 1) authority = $"[{authority}]";
        var hasPort = PortRegex().IsMatch(authority);
        string[] tries = hasPort
            ? [$"https://{authority}{path}", $"http://{authority}{path}"]
            : [$"https://{authority}{path}", $"http://{authority}:{DefaultPort}{path}", $"http://{authority}{path}"];
        var result = new List<Uri>();
        foreach (var t in tries)
        {
            if (Base(t) is { } url && !result.Contains(url)) result.Add(url);
        }
        return result;
    }

    /// <summary>A base URL without query or fragment; null when it isn't one.</summary>
    static Uri? Base(string text)
    {
        if (!Uri.TryCreate(text, UriKind.Absolute, out var url)) return null;
        if (url.Scheme is not ("http" or "https") || string.IsNullOrEmpty(url.Host)) return null;
        var builder = new UriBuilder(url) { Query = "", Fragment = "" };
        return builder.Uri;
    }

    /// <summary>The base URL after following redirects to `&lt;base&gt;/api/server`.</summary>
    public static Uri BaseOf(Uri finalUrl)
    {
        var text = new UriBuilder(finalUrl) { Query = "", Fragment = "" }.Uri.ToString().TrimEnd('/');
        if (text.EndsWith("/api/server", StringComparison.Ordinal)) text = text[..^"/api/server".Length];
        return Uri.TryCreate(text, UriKind.Absolute, out var url) ? url : finalUrl;
    }

    /// <summary>How a base URL is shown and saved: no trailing slash.</summary>
    public static string Display(Uri url) => url.ToString().TrimEnd('/');

    /// <summary>
    /// Whether a host is on the home network (or a private network such as
    /// Tailscale): private and link-local IPv4 and IPv6 addresses, `.local`
    /// names and names without a dot.
    /// </summary>
    public static bool IsLocal(string host)
    {
        var h = host.TrimStart('[').TrimEnd(']').ToLowerInvariant();
        if (Ipv4(h) is var (a, b))
        {
            return a == 10 || a == 127 ||
                (a == 172 && b is >= 16 and <= 31) ||
                (a == 192 && b == 168) ||
                (a == 100 && b is >= 64 and <= 127) ||
                (a == 169 && b == 254);
        }
        if (h.Contains(':'))
        {
            if (h == "::1") return true;
            var head = h.Split(':')[0];
            if (head.Length == 0) head = "0";
            if (!int.TryParse(head, NumberStyles.HexNumber, CultureInfo.InvariantCulture, out var first)) return false;
            return (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80;
        }
        return h.EndsWith(".local", StringComparison.Ordinal) || !h.Contains('.');
    }

    /// <summary>Warn before sending a password over http to a public address.</summary>
    public static bool IsInsecurePublic(Uri url) => url.Scheme != "https" && !IsLocal(url.Host);

    static (int, int)? Ipv4(string host)
    {
        var parts = host.Split('.');
        if (parts.Length != 4) return null;
        var numbers = new int[4];
        for (var i = 0; i < 4; i++)
        {
            if (!int.TryParse(parts[i], NumberStyles.None, CultureInfo.InvariantCulture, out numbers[i]) || numbers[i] > 255) return null;
        }
        return (numbers[0], numbers[1]);
    }
}
