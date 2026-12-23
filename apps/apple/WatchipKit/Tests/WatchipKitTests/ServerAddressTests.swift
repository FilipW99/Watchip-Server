import Foundation
import Testing
@testable import WatchipKit

@Suite struct ServerAddressTests {
    func strings(_ input: String) -> [String] {
        ServerAddress.candidates(for: input).map(\.absoluteString)
    }

    @Test func plainHostTriesHTTPSThenWatchipPortThenHTTP() {
        #expect(strings("192.168.1.20") == [
            "https://192.168.1.20",
            "http://192.168.1.20:8460",
            "http://192.168.1.20",
        ])
        #expect(strings("  Watchip.Example.com/ ") == [
            "https://watchip.example.com",
            "http://watchip.example.com:8460",
            "http://watchip.example.com",
        ])
    }

    @Test func hostWithPortTriesHTTPSThenHTTP() {
        #expect(strings("nas.local:8460") == ["https://nas.local:8460", "http://nas.local:8460"])
    }

    @Test func schemeIsTriedAlone() {
        #expect(strings("http://10.0.0.5") == ["http://10.0.0.5"])
        #expect(strings("HTTPS://media.example.com:8443/watchip/") == ["https://media.example.com:8443/watchip"])
    }

    @Test func pathIsKeptAndPageDropped() {
        #expect(strings("http://192.168.1.20:8460/#/item/42") == ["http://192.168.1.20:8460"])
        #expect(strings("example.com/watchip") == [
            "https://example.com/watchip",
            "http://example.com:8460/watchip",
            "http://example.com/watchip",
        ])
    }

    @Test func ipv6() {
        #expect(strings("[fd00::12]:8460") == ["https://[fd00::12]:8460", "http://[fd00::12]:8460"])
        #expect(strings("fd00::12") == [
            "https://[fd00::12]",
            "http://[fd00::12]:8460",
            "http://[fd00::12]",
        ])
    }

    @Test func rejectsWhatCantBeAnAddress() {
        #expect(strings("").isEmpty)
        #expect(strings("ftp://example.com").isEmpty)
        #expect(strings("my server").isEmpty)
        #expect(strings("host:99999").isEmpty)
        #expect(strings("host:abc").isEmpty)
        #expect(strings("[fd00::12").isEmpty)
    }

    @Test func baseFromRedirectedInfoURL() {
        let url = URL(string: "https://media.example.com/watchip/api/server")!
        #expect(ServerAddress.base(fromInfoURL: url)?.absoluteString == "https://media.example.com/watchip")
        #expect(ServerAddress.base(fromInfoURL: URL(string: "https://example.com/other")!) == nil)
    }

    @Test func displayHost() {
        #expect(ServerAddress.displayHost(URL(string: "http://192.168.1.20:8460")!) == "192.168.1.20:8460")
        #expect(ServerAddress.displayHost(URL(string: "https://example.com/watchip")!) == "example.com")
        #expect(ServerAddress.display(URL(string: "http://192.168.1.20:8460")!) == "192.168.1.20:8460")
        #expect(ServerAddress.display(URL(string: "https://example.com")!) == "https://example.com")
    }

    @Test(arguments: [
        ("http://192.168.1.20:8460", true),
        ("http://10.1.2.3", true),
        ("http://172.16.0.1", true),
        ("http://172.32.0.1", false),
        ("http://100.101.102.103", true),
        ("http://100.128.0.1", false),
        ("http://169.254.10.1", true),
        ("http://127.0.0.1:8460", true),
        ("http://[fd00::12]:8460", true),
        ("http://[fe80::1]", true),
        ("http://[2001:db8::1]", false),
        ("http://nas.local:8460", true),
        ("http://nas:8460", true),
        ("http://watchip.example.com", false),
        ("http://8.8.8.8", false),
    ])
    func localAddresses(url: String, local: Bool) {
        #expect(ServerAddress.isLocal(URL(string: url)!) == local)
    }
}
