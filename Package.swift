// swift-tools-version: 6.0
import Foundation
import PackageDescription

let localCore = ProcessInfo.processInfo.environment["EGGMAIL_LOCAL_CORE"]
let core: Target =
    if let localCore {
        .binaryTarget(name: "EggMailCoreFFI", path: localCore)
    } else {
        .binaryTarget(
            name: "EggMailCoreFFI",
            url: "https://github.com/eggspot/EggMail/releases/download/v0.2.0/eggmail-sdk-apple-0.2.0.xcframework.zip",
            checksum: "0000000000000000000000000000000000000000000000000000000000000000"
        )
    }

let package = Package(
    name: "EggMail",
    defaultLocalization: "en",
    platforms: [.iOS(.v18), .macOS(.v15)],
    products: [
        .library(name: "EggMailKit", targets: ["EggMailKit"]),
        .library(name: "EggMailUI", targets: ["EggMailUI"]),
    ],
    targets: [
        core,
        .target(name: "EggMailCore", dependencies: ["EggMailCoreFFI"], path: "sdk/apple/Sources/EggMailCore"),
        .target(name: "EggMailKit", dependencies: ["EggMailCore"], path: "sdk/apple/Sources/EggMailKit"),
        .target(
            name: "EggMailUI",
            dependencies: ["EggMailKit"],
            path: "sdk/apple/Sources/EggMailUI",
            resources: [.process("Resources")]
        ),
        .testTarget(name: "EggMailKitTests", dependencies: ["EggMailKit"], path: "sdk/apple/Tests/EggMailKitTests"),
        .testTarget(name: "EggMailUITests", dependencies: ["EggMailUI"], path: "sdk/apple/Tests/EggMailUITests"),
    ]
)
