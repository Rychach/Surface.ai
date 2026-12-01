// swift-tools-version:5.10
import PackageDescription

// Surface for Mac: a desktop app around the Marie web app
// (https://surface-marie.fly.dev/marie/). Build the .app with ./build.sh.
let package = Package(
    name: "Surface",
    platforms: [.macOS(.v14)],
    targets: [
        .executableTarget(name: "Surface", path: "Sources/Surface")
    ]
)
