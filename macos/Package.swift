// swift-tools-version: 5.10
// The macOS app: a SwiftUI shell around the Rust core (../src), which is linked
// in as a static library. Build with ./build-app.sh, which builds both halves.
import PackageDescription

let package = Package(
    name: "HeyListen",
    platforms: [.macOS(.v14)],
    dependencies: [
        // In-app updates.
        .package(url: "https://github.com/sparkle-project/Sparkle", from: "2.11.0")
    ],
    targets: [
        // The C header for the Rust core's interface (src/ffi.rs).
        .target(name: "CHeyListen"),
        .executableTarget(
            name: "HeyListen",
            dependencies: ["CHeyListen", .product(name: "Sparkle", package: "Sparkle")],
            linkerSettings: [
                // libhey_listen.a itself is found through -L, set by build-app.sh.
                .linkedLibrary("hey_listen"),
                // What the Rust core and whisper.cpp need (from
                // `cargo rustc -- --print native-static-libs`).
                .linkedLibrary("c++"),
                .linkedLibrary("iconv"),
                .linkedFramework("Accelerate"),
                .linkedFramework("Metal"),
                .linkedFramework("MetalKit"),
                .linkedFramework("CoreVideo"),
                .linkedFramework("CoreData"),
                .linkedFramework("CoreText"),
                .linkedFramework("CoreImage"),
                .linkedFramework("CoreGraphics"),
                .linkedFramework("CloudKit"),
                .linkedFramework("QuartzCore"),
                .linkedFramework("AudioToolbox"),
                .linkedFramework("CoreAudio"),
                .linkedFramework("ApplicationServices"),
            ]
        ),
    ]
)
