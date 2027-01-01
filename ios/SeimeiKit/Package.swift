// swift-tools-version:5.9
import PackageDescription

// The app's protocol code with no UI: it builds and tests with Foundation alone, on macOS or Linux.
let package = Package(
    name: "SeimeiKit",
    platforms: [.iOS(.v17), .macOS(.v13)],
    products: [
        .library(name: "SeimeiKit", targets: ["SeimeiKit"])
    ],
    targets: [
        .target(name: "SeimeiKit"),
        .testTarget(name: "SeimeiKitTests", dependencies: ["SeimeiKit"]),
    ]
)
