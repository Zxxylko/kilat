// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "KilatMacOS",
    platforms: [
        .macOS("27.0")
    ],
    products: [
        .executable(name: "Kilat", targets: ["KilatApp"])
    ],
    targets: [
        .target(
            name: "kilat_coreFFI",
            path: "Sources/KilatCoreFFI",
            publicHeadersPath: "include"
        ),
        .target(
            name: "KilatCore",
            dependencies: ["kilat_coreFFI"],
            path: "Sources/KilatCore",
            swiftSettings: [
                .swiftLanguageMode(.v5)
            ]
        ),
        .executableTarget(
            name: "KilatApp",
            dependencies: ["KilatCore"],
            path: "Sources/KilatApp",
            swiftSettings: [
                .swiftLanguageMode(.v6)
            ],
            linkerSettings: [
                .unsafeFlags([
                    "-L../../target/release",
                    "../../target/release/libkilat_core.a",
                    "/opt/homebrew/opt/openssl@3/lib/libcrypto.a",
                    "-Xlinker", "-dead_strip"
                ]),
                .linkedLibrary("iconv"),
                .linkedFramework("Security"),
                .linkedFramework("CoreFoundation"),
                .linkedFramework("LocalAuthentication"),
                .linkedFramework("AppKit"),
                .linkedFramework("SwiftUI"),
                .linkedFramework("ImageIO"),
                .linkedFramework("CoreImage"),
                .linkedFramework("UserNotifications")
            ]
        )
    ]
)
