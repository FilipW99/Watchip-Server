// Finding Watchip servers on the home network (docs/connecting.md
// section 4): Bonjour, plus a sweep of port 8460 on this device's /24 for
// servers in Docker, whose announcements don't leave the container.

#if canImport(Network)
import Foundation
import Network
import Observation

@MainActor
@Observable
public final class ServerDiscovery {
    /// Servers found so far, each confirmed with `GET /api/server`.
    public private(set) var servers: [FoundServer] = []
    /// True while the network sweep runs.
    public private(set) var searching = false

    @ObservationIgnored private var browser: NWBrowser?
    @ObservationIgnored private var sweep: Task<Void, Never>?
    @ObservationIgnored private var resolving: [NWBrowser.Result: NWConnection] = [:]
    @ObservationIgnored private var checked: Set<URL> = []

    public init() {}

    public func start() {
        stop()
        startBrowsing()
        searching = true
        sweep = Task { [weak self] in
            await self?.sweepSubnets()
            self?.searching = false
        }
    }

    public func stop() {
        browser?.cancel()
        browser = nil
        sweep?.cancel()
        sweep = nil
        for connection in resolving.values { connection.cancel() }
        resolving = [:]
        checked = []
        searching = false
    }

    private func add(_ found: FoundServer) {
        let id = found.info.id ?? found.baseURL.absoluteString
        if let index = servers.firstIndex(where: { ($0.info.id ?? $0.baseURL.absoluteString) == id }) {
            // Keep the first address found; Bonjour and the sweep may both
            // find a server.
            if servers[index].info != found.info { servers[index].info = found.info }
        } else {
            servers.append(found)
            servers.sort { $0.info.name.localizedCaseInsensitiveCompare($1.info.name) == .orderedAscending }
        }
    }

    /// Confirms an address is Watchip, once per address.
    private func check(_ base: URL, timeout: TimeInterval) async {
        guard !checked.contains(base) else { return }
        checked.insert(base)
        if case .success(let found) = await ServerCheck.find(
            candidates: [base], shownHost: base.absoluteString, transport: Self.sweepTransport, timeout: timeout
        ) {
            add(found)
        }
    }

    // MARK: Bonjour

    public static let serviceType = "_watchip._tcp"

    private func startBrowsing() {
        let browser = NWBrowser(for: .bonjourWithTXTRecord(type: Self.serviceType, domain: "local."), using: .tcp)
        browser.browseResultsChangedHandler = { [weak self] results, _ in
            MainActor.assumeIsolated {
                for result in results { self?.resolve(result) }
            }
        }
        browser.start(queue: .main)
        self.browser = browser
    }

    /// Finds a service's IPv4 address and port by connecting to it.
    private func resolve(_ result: NWBrowser.Result) {
        guard resolving[result] == nil else { return }
        let parameters = NWParameters.tcp
        if let ip = parameters.defaultProtocolStack.internetProtocol as? NWProtocolIP.Options {
            ip.version = .v4
        }
        let connection = NWConnection(to: result.endpoint, using: parameters)
        resolving[result] = connection
        connection.stateUpdateHandler = { [weak self, weak connection] state in
            MainActor.assumeIsolated {
                guard let connection else { return }
                switch state {
                case .ready:
                    let endpoint = connection.currentPath?.remoteEndpoint
                    connection.cancel()
                    if case .hostPort(let host, let port)? = endpoint, let url = Self.url(host: host, port: port.rawValue) {
                        Task { await self?.check(url, timeout: 5) }
                    }
                case .failed, .cancelled:
                    connection.cancel()
                default:
                    break
                }
            }
        }
        connection.start(queue: .main)
    }

    static func url(host: NWEndpoint.Host, port: UInt16) -> URL? {
        switch host {
        case .ipv4(let address):
            let text = address.rawValue.map(String.init).joined(separator: ".")
            return URL(string: "http://\(text):\(port)")
        case .name(let name, _):
            return URL(string: "http://\(name):\(port)")
        default:
            return nil
        }
    }

    // MARK: Sweep

    /// Requests that give up quickly: most addresses on a home network
    /// don't answer at all.
    static let sweepTransport: URLSessionTransport = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 1.5
        configuration.timeoutIntervalForResource = 3
        configuration.waitsForConnectivity = false
        configuration.httpMaximumConnectionsPerHost = 1
        return URLSessionTransport(session: URLSession(configuration: configuration))
    }()

    private func sweepSubnets() async {
        for own in LocalNetwork.ipv4Addresses() {
            let prefix = own.prefix(3).map(String.init).joined(separator: ".")
            var queue = (1...254).filter { $0 != own[3] }.compactMap {
                URL(string: "http://\(prefix).\($0):\(ServerAddress.defaultPort)")
            }[...]
            await withTaskGroup(of: Void.self) { group in
                // At most 32 at a time.
                for _ in 0..<32 {
                    guard let url = queue.popFirst() else { break }
                    group.addTask { [weak self] in await self?.check(url, timeout: 1.5) }
                }
                while await group.next() != nil {
                    if Task.isCancelled {
                        group.cancelAll()
                        return
                    }
                    if let url = queue.popFirst() {
                        group.addTask { [weak self] in await self?.check(url, timeout: 1.5) }
                    }
                }
            }
        }
    }
}

public enum LocalNetwork {
    /// IPv4 addresses of this device's Wi-Fi and Ethernet interfaces (not
    /// cellular or VPN), as four numbers each.
    public static func ipv4Addresses() -> [[Int]] {
        var addresses: [[Int]] = []
        var list: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&list) == 0, let first = list else { return [] }
        defer { freeifaddrs(list) }
        for pointer in sequence(first: first, next: { $0.pointee.ifa_next }) {
            let entry = pointer.pointee
            let flags = Int32(entry.ifa_flags)
            guard let address = entry.ifa_addr,
                  address.pointee.sa_family == UInt8(AF_INET),
                  flags & IFF_UP != 0, flags & IFF_LOOPBACK == 0,
                  String(cString: entry.ifa_name).hasPrefix("en")
            else { continue }
            var octets: [Int] = []
            address.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { ipv4 in
                let value = UInt32(bigEndian: ipv4.pointee.sin_addr.s_addr)
                octets = [Int(value >> 24), Int((value >> 16) & 0xff), Int((value >> 8) & 0xff), Int(value & 0xff)]
            }
            // A /24 sweep only makes sense on a private network.
            let isPrivate = octets[0] == 10 || (octets[0] == 172 && (16...31).contains(octets[1]))
                || (octets[0] == 192 && octets[1] == 168)
            if isPrivate && !addresses.contains(octets) { addresses.append(octets) }
        }
        return addresses
    }
}
#endif
