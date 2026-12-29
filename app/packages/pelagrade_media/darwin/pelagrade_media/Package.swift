// swift-tools-version: 5.9
import PackageDescription

let package = Package(
  name: "pelagrade_media",
  platforms: [.iOS("15.0"), .macOS("12.0")],
  products: [.library(name: "pelagrade-media", targets: ["pelagrade_media"])],
  dependencies: [.package(name: "FlutterFramework", path: "../FlutterFramework")],
  targets: [
    .target(
      name: "pelagrade_media",
      dependencies: [.product(name: "FlutterFramework", package: "FlutterFramework")])
  ]
)
