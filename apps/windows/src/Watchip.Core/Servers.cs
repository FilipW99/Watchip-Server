using System.Text.Json;

namespace Watchip.Core;

/// <summary>A server the user has connected to, keyed by its id.</summary>
public sealed record SavedServer
{
    public string Id { get; init; } = "";
    public string Name { get; init; } = "";
    public string? Version { get; init; }
    /// <summary>Base URLs that worked, the last good one first.</summary>
    public List<string> Addresses { get; init; } = [];
    /// <summary>Who is signed in, when someone is.</summary>
    public string? Username { get; init; }

    public string Address => Addresses.FirstOrDefault() ?? "";
}

/// <summary>What is saved on disk: the servers, and the one the app opens with.</summary>
public sealed record SavedServers
{
    public List<SavedServer> Servers { get; init; } = [];
    public string? Current { get; init; }
}

/// <summary>The saved servers' merging rules, without storage (so they can be tested).</summary>
public static class ServerList
{
    const int MaxAddresses = 5;

    /// <summary>
    /// Adds a server found at [address], or updates the saved one with the
    /// same id: a known server at a new address isn't saved twice.
    /// </summary>
    public static List<SavedServer> Remember(List<SavedServer> list, ServerInfo info, string address)
    {
        if (info.Id is not { } id) return list;
        var existing = list.Find(s => s.Id == id);
        var updated = new SavedServer
        {
            Id = id,
            Name = info.Name,
            Version = info.Version,
            Addresses = new[] { address }.Concat(existing?.Addresses ?? []).Distinct().Take(MaxAddresses).ToList(),
            Username = existing?.Username,
        };
        return [updated, .. list.Where(s => s.Id != id)];
    }

    public static List<SavedServer> Update(List<SavedServer> list, string id, Func<SavedServer, SavedServer> change) =>
        list.Select(s => s.Id == id ? change(s) : s).ToList();
}

/// <summary>Where sign-in tokens are kept (the Windows app uses Windows' Credential Manager).</summary>
public interface ITokenStore
{
    string? Get(string serverId);
    void Set(string serverId, string? token);
}

/// <summary>Tokens kept in memory only, for tests.</summary>
public sealed class MemoryTokenStore : ITokenStore
{
    readonly Dictionary<string, string> tokens = [];

    public string? Get(string serverId) => tokens.GetValueOrDefault(serverId);

    public void Set(string serverId, string? token)
    {
        if (token == null) tokens.Remove(serverId);
        else tokens[serverId] = token;
    }
}

/// <summary>Saved servers in a JSON file; tokens apart, in <see cref="ITokenStore"/>.</summary>
public sealed class ServerStore(string directory, ITokenStore tokens)
{
    readonly string file = Path.Combine(directory, "servers.json");

    public SavedServers Load()
    {
        try
        {
            if (!File.Exists(file)) return new SavedServers();
            return JsonSerializer.Deserialize(File.ReadAllText(file), ApiJson.Default.SavedServers) ?? new SavedServers();
        }
        catch (Exception e) when (e is IOException or JsonException or UnauthorizedAccessException)
        {
            return new SavedServers();
        }
    }

    public void Save(SavedServers saved)
    {
        Directory.CreateDirectory(directory);
        var temp = file + ".tmp";
        File.WriteAllText(temp, JsonSerializer.Serialize(saved, ApiJson.Default.SavedServers));
        File.Move(temp, file, overwrite: true);
    }

    public string? Token(string id) => tokens.Get(id);

    public void SetToken(string id, string? token) => tokens.Set(id, token);
}
