// swift-tools-version: 6.0

// Everything in the Apple app that doesn't draw: the Watchip API, finding
// and checking servers, saved servers, subtitles and what the device plays.
// It builds on Linux too (without discovery, the keychain and device
// checks), so `swift test` runs anywhere.

import PackageDescription

let package = Package(
    name: "WatchipKit",
    platforms: [.iOS(.v17), .tvOS(.v17), .macOS(.v14)],
    products: [
        .library(name: "WatchipKit", targets: ["WatchipKit"]),
    ],
    targets: [
        .target(name: "WatchipKit"),
        .testTarget(name: "WatchipKitTests", dependencies: ["WatchipKit"]),
    ]
)
