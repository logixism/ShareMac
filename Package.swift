// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "ShareMac",
    platforms: [.macOS(.v15)],
    products: [
        .executable(name: "ShareMac", targets: ["ShareMac"])
    ],
    targets: [
        .executableTarget(
            name: "ShareMac",
            path: "Sources/ShareMac",
            swiftSettings: [
                .swiftLanguageMode(.v5)
            ],
            linkerSettings: [
                .linkedFramework("Carbon"),
                .linkedFramework("ScreenCaptureKit"),
                .linkedFramework("Vision"),
                .linkedFramework("QuickLookThumbnailing"),
                .linkedFramework("ServiceManagement"),
            ]
        )
    ]
)
