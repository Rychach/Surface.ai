// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "FactoryBar",
    platforms: [.macOS(.v13)],
    targets: [
        // Models, validation and the bridge to factory/fac.py. No UI, so it can be tested.
        .target(name: "FactoryCore"),
        .executableTarget(name: "FactoryBar", dependencies: ["FactoryCore"]),
        .testTarget(name: "FactoryCoreTests", dependencies: ["FactoryCore"]),
    ]
)
