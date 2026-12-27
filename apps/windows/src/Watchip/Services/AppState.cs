using Microsoft.UI.Dispatching;
using Watchip.Core;

namespace Watchip;

/// <summary>The server the app is signed in to.</summary>
public sealed record Session(SavedServer Server, WatchipApi Api);

/// <summary>App-wide state: the HTTP client, saved servers, and the signed-in session.</summary>
public sealed class AppState
{
    /// <summary>Shown to the user in the server's list of signed-in devices.</summary>
    public const string DeviceName = "Windows PC";

    readonly DispatcherQueue ui;
    readonly ServerStore store;
    string? currentId;

    public HttpClient Http { get; } = new(new SocketsHttpHandler
    {
        ConnectTimeout = TimeSpan.FromSeconds(10),
        PooledConnectionLifetime = TimeSpan.FromMinutes(5),
    })
    { Timeout = TimeSpan.FromSeconds(60) };

    public Connector Connector { get; } = new();

    public List<SavedServer> Servers { get; private set; }

    public Session? Session { get; private set; }

    public AppSettings Settings { get; } = AppSettings.Load();

    /// <summary>The session started or ended: the window shows the server's pages or the server list.</summary>
    public event Action? SessionChanged;

    /// <summary>A server that signed the app out: the server list opens its sign-in.</summary>
    public SavedServer? NeedsSignIn { get; set; }

    public AppState(DispatcherQueue ui)
    {
        this.ui = ui;
        store = new ServerStore(AppPaths.Data, new TokenVault());
        var saved = store.Load();
        Servers = saved.Servers;
        currentId = saved.Current;
        var server = Servers.Find(s => s.Id == currentId);
        if (server != null && store.Token(server.Id) is { } token) Session = new Session(server, Api(server.Address, token, server.Id));
    }

    public WatchipApi Api(string address, string? token, string? serverId = null) =>
        new(Http, new Uri(address), token, () =>
        {
            if (serverId != null) ui.TryEnqueue(() => TokenRevoked(serverId));
        });

    public bool HasToken(SavedServer server) => store.Token(server.Id) != null;

    void Save() => store.Save(new SavedServers { Servers = Servers, Current = currentId });

    /// <summary>Saves a server that answered, or updates the saved one with its id.</summary>
    public SavedServer? Remember(Probe.Found found)
    {
        Servers = ServerList.Remember(Servers, found.Info, Addresses.Display(found.Base));
        Save();
        return Servers.Find(s => s.Id == found.Info.Id);
    }

    /// <summary>Opens a saved server that is signed in, at the address that answered.</summary>
    public void Open(SavedServer server)
    {
        if (store.Token(server.Id) is not { } token) return;
        currentId = server.Id;
        Save();
        Session = new Session(server, Api(server.Address, token, server.Id));
        SessionChanged?.Invoke();
    }

    public void SignedIn(SavedServer server, LoginResponse login)
    {
        store.SetToken(server.Id, login.Token);
        Servers = ServerList.Update(Servers, server.Id, s => s with { Username = login.User.Username });
        Save();
        Open(Servers.First(s => s.Id == server.Id));
    }

    /// <summary>Goes back to the server list, staying signed in.</summary>
    public void LeaveServer()
    {
        currentId = null;
        Save();
        Session = null;
        SessionChanged?.Invoke();
    }

    /// <summary>Signs out of the current server (telling it, when it can be reached).</summary>
    public async Task SignOut()
    {
        if (Session is not { } current) return;
        try
        {
            await current.Api.Logout();
        }
        catch (ApiException)
        {
        }
        ForgetToken(current.Server.Id);
        LeaveServer();
    }

    public void Forget(SavedServer server)
    {
        store.SetToken(server.Id, null);
        Servers = Servers.Where(s => s.Id != server.Id).ToList();
        if (currentId == server.Id) currentId = null;
        Save();
        if (Session?.Server.Id == server.Id)
        {
            Session = null;
            SessionChanged?.Invoke();
        }
    }

    /// <summary>
    /// When the server can't be reached at its last good address, tries the
    /// others it was reached at (a home address, a public one). True when
    /// the session moved to one that answered.
    /// </summary>
    public async Task<bool> Failover()
    {
        if (Session is not { } current) return false;
        foreach (var address in current.Server.Addresses.Skip(1))
        {
            if (!Uri.TryCreate(address, UriKind.Absolute, out var url)) continue;
            if (await Connector.ProbeAsync(url) is Probe.Found found && found.Info.Id == current.Server.Id)
            {
                if (Remember(found) is not { } server) return false;
                Open(server);
                return true;
            }
        }
        return false;
    }

    void ForgetToken(string id)
    {
        store.SetToken(id, null);
        Servers = ServerList.Update(Servers, id, s => s with { Username = null });
        Save();
    }

    /// <summary>The server no longer accepts the token: sign in again.</summary>
    void TokenRevoked(string id)
    {
        ForgetToken(id);
        if (Session?.Server.Id != id) return;
        Session = null;
        NeedsSignIn = Servers.Find(s => s.Id == id);
        SessionChanged?.Invoke();
    }
}
