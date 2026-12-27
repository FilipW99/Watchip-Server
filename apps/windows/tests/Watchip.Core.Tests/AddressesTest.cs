using Watchip.Core;

namespace Watchip.Core.Tests;

[TestClass]
public sealed class AddressesTest
{
    static List<string> Tries(string typed) => Addresses.Candidates(typed).Select(Addresses.Display).ToList();

    [TestMethod]
    public void HostWithoutPortTriesHttpsThenWatchipsPortThenHttp()
    {
        CollectionAssert.AreEqual(
            new[] { "https://media.example.com", "http://media.example.com:8460", "http://media.example.com" },
            Tries("media.example.com"));
    }

    [TestMethod]
    public void HostWithPortTriesHttpsThenHttp()
    {
        CollectionAssert.AreEqual(new[] { "https://192.168.1.20:8460", "http://192.168.1.20:8460" }, Tries(" 192.168.1.20:8460/ "));
    }

    [TestMethod]
    public void SchemeIsKeptAsTyped()
    {
        CollectionAssert.AreEqual(new[] { "http://nas.local:8460" }, Tries("http://nas.local:8460"));
        CollectionAssert.AreEqual(new[] { "https://example.com/watchip" }, Tries("https://example.com/watchip/"));
        Assert.AreEqual(0, Tries("ftp://example.com").Count);
    }

    [TestMethod]
    public void PathBehindAReverseProxyIsKept()
    {
        CollectionAssert.AreEqual(
            new[] { "https://example.com/watchip", "http://example.com:8460/watchip", "http://example.com/watchip" },
            Tries("example.com/watchip"));
    }

    [TestMethod]
    public void Ipv6LiteralsGetBrackets()
    {
        CollectionAssert.AreEqual(new[] { "https://[fd00::12]:8460", "http://[fd00::12]:8460" }, Tries("[fd00::12]:8460"));
        Assert.AreEqual("http://[fd00::12]:8460", Tries("fd00::12")[1]);
    }

    [TestMethod]
    public void NonsenseIsNoAddress()
    {
        Assert.AreEqual(0, Tries("").Count);
        Assert.AreEqual(0, Tries("two words").Count);
        Assert.AreEqual(0, Tries("user@host").Count);
    }

    [TestMethod]
    public void BaseOfStripsTheApiPath()
    {
        Assert.AreEqual("https://example.com/watchip", Addresses.Display(Addresses.BaseOf(new Uri("https://example.com/watchip/api/server"))));
        Assert.AreEqual("http://10.0.0.2:8460", Addresses.Display(Addresses.BaseOf(new Uri("http://10.0.0.2:8460/api/server?x=1"))));
    }

    [TestMethod]
    public void LocalAddresses()
    {
        foreach (var host in new[] { "192.168.1.20", "10.1.2.3", "172.16.0.1", "172.31.255.1", "100.64.0.1", "169.254.1.1", "127.0.0.1", "nas", "nas.local", "[fd00::1]", "fe80::1", "::1" })
            Assert.IsTrue(Addresses.IsLocal(host), host);
        foreach (var host in new[] { "8.8.8.8", "172.32.0.1", "100.128.0.1", "example.com", "2001:db8::1" })
            Assert.IsFalse(Addresses.IsLocal(host), host);
        Assert.IsTrue(Addresses.IsInsecurePublic(new Uri("http://example.com")));
        Assert.IsFalse(Addresses.IsInsecurePublic(new Uri("https://example.com")));
        Assert.IsFalse(Addresses.IsInsecurePublic(new Uri("http://192.168.1.2:8460")));
    }
}
