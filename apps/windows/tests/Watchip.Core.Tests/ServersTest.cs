using Watchip.Core;

namespace Watchip.Core.Tests;

[TestClass]
public sealed class ServersTest
{
    static ServerInfo Info(string id, string name = "Home") => new() { Product = "watchip", Id = id, Name = name, Version = "1.0.2" };

    [TestMethod]
    public void AKnownServerAtANewAddressIsUpdatedNotAdded()
    {
        var list = ServerList.Remember([], Info("a"), "http://192.168.1.2:8460");
        list = ServerList.Update(list, "a", s => s with { Username = "filip" });
        list = ServerList.Remember(list, Info("b"), "http://10.0.0.5:8460");
        list = ServerList.Remember(list, Info("a", "Renamed"), "https://media.example.com");
        Assert.AreEqual(2, list.Count);
        Assert.AreEqual("a", list[0].Id);
        Assert.AreEqual("Renamed", list[0].Name);
        Assert.AreEqual("filip", list[0].Username);
        CollectionAssert.AreEqual(new[] { "https://media.example.com", "http://192.168.1.2:8460" }, list[0].Addresses);
    }

    [TestMethod]
    public void ServersWithoutAnIdAreNotSaved()
    {
        Assert.AreEqual(0, ServerList.Remember([], new ServerInfo { Name = "Old" }, "http://x").Count);
    }

    [TestMethod]
    public void StoreRoundTrips()
    {
        var dir = Path.Combine(Path.GetTempPath(), "watchip-test-" + Guid.NewGuid());
        try
        {
            var tokens = new MemoryTokenStore();
            var store = new ServerStore(dir, tokens);
            Assert.AreEqual(0, store.Load().Servers.Count);
            var list = ServerList.Remember([], Info("a"), "http://192.168.1.2:8460");
            store.Save(new SavedServers { Servers = list, Current = "a" });
            store.SetToken("a", "secret");
            var loaded = new ServerStore(dir, tokens).Load();
            Assert.AreEqual("a", loaded.Current);
            Assert.AreEqual("http://192.168.1.2:8460", loaded.Servers.Single().Address);
            Assert.AreEqual("secret", store.Token("a"));
            Assert.IsFalse(File.ReadAllText(Path.Combine(dir, "servers.json")).Contains("secret"));
        }
        finally
        {
            if (Directory.Exists(dir)) Directory.Delete(dir, true);
        }
    }

    [TestMethod]
    public void SweepSkipsOwnAddresses()
    {
        var own = new[] { System.Net.IPAddress.Parse("192.168.1.20"), System.Net.IPAddress.Parse("192.168.1.30") };
        var hosts = NetworkSweep.Hosts(own).ToList();
        Assert.AreEqual(252, hosts.Count);
        Assert.IsFalse(hosts.Contains("192.168.1.20"));
        Assert.IsTrue(hosts.Contains("192.168.1.1"));
    }
}
