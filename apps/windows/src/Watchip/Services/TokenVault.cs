using Watchip.Core;
using Windows.Security.Credentials;

namespace Watchip;

/// <summary>
/// Sign-in tokens in Windows' Credential Manager (one entry per server),
/// so they're encrypted for this Windows user and never in a plain file.
/// </summary>
public sealed class TokenVault : ITokenStore
{
    const string Resource = "Watchip";
    readonly PasswordVault vault = new();

    public string? Get(string serverId)
    {
        try
        {
            var credential = vault.Retrieve(Resource, serverId);
            credential.RetrievePassword();
            return credential.Password;
        }
        catch (Exception)
        {
            // Retrieve throws when there's no such entry.
            return null;
        }
    }

    public void Set(string serverId, string? token)
    {
        try
        {
            foreach (var old in vault.FindAllByResource(Resource).Where(c => c.UserName == serverId)) vault.Remove(old);
        }
        catch (Exception)
        {
            // FindAllByResource throws when there are none.
        }
        if (token != null) vault.Add(new PasswordCredential(Resource, serverId, token));
    }
}
