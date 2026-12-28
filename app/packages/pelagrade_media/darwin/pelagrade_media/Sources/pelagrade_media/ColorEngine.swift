import CoreVideo
import Foundation

struct MediaError: Error {
  let code: String
  let message: String

  static let cancelled = MediaError(code: "cancelled", message: "Cancelled.")
}

/// Mirrors PgFrame in engine/include/pelagrade.h.
struct PgFrame {
  var format: UInt32
  var width: UInt32
  var height: UInt32
  var stride: UInt32
  var data: UnsafeMutablePointer<UInt8>?
  var uvStride: UInt32
  var uv: UnsafeMutablePointer<UInt8>?
  var fullRange: UInt32

  static let rgba: UInt32 = 0
  static let nv12: UInt32 = 1
  static let p010: UInt32 = 2

  /// The buffer must stay locked while the frame is in use.
  init(_ buffer: CVPixelBuffer) throws {
    let pixels = CVPixelBufferGetPixelFormatType(buffer)
    switch pixels {
    case kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange: format = PgFrame.nv12
    case kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange: format = PgFrame.p010
    default: throw MediaError(code: "decode_failed", message: "This clip decodes to an unknown pixel format.")
    }
    width = UInt32(CVPixelBufferGetWidth(buffer))
    height = UInt32(CVPixelBufferGetHeight(buffer))
    stride = UInt32(CVPixelBufferGetBytesPerRowOfPlane(buffer, 0))
    data = CVPixelBufferGetBaseAddressOfPlane(buffer, 0)?.assumingMemoryBound(to: UInt8.self)
    uvStride = UInt32(CVPixelBufferGetBytesPerRowOfPlane(buffer, 1))
    uv = CVPixelBufferGetBaseAddressOfPlane(buffer, 1)?.assumingMemoryBound(to: UInt8.self)
    fullRange = 0
  }

  init(rgba pointer: UnsafeMutablePointer<UInt8>, width: Int, height: Int) {
    format = PgFrame.rgba
    self.width = UInt32(width)
    self.height = UInt32(height)
    stride = UInt32(width * 4)
    data = pointer
    uvStride = 0
    uv = nil
    fullRange = 1
  }
}

/// The Rust engine's functions, at addresses that the Dart side looked up.
struct ColorEngine {
  typealias Text = UnsafePointer<CChar>
  typealias Reply = UnsafeMutablePointer<CChar>
  private typealias StringFree = @convention(c) (Reply?) -> Void
  private typealias ScanNew = @convention(c) (Text) -> Reply?
  private typealias ScanFrame = @convention(c) (UInt64, Double, UnsafeRawPointer) -> Reply?
  private typealias ScanFinish = @convention(c) (UInt64, Text) -> Reply?
  private typealias ScanFree = @convention(c) (UInt64) -> Void
  private typealias RenderFrame = @convention(c) (Text?, Double, UnsafeRawPointer, UnsafeMutableRawPointer) -> Reply?

  private let stringFree: StringFree
  private let scanNew: ScanNew
  private let scanFrame: ScanFrame
  private let scanFinish: ScanFinish
  private let scanFree: ScanFree
  private let renderFrame: RenderFrame

  init?(addresses: [String: NSNumber]) {
    func pointer(_ name: String) -> UnsafeRawPointer? {
      addresses[name].flatMap { UnsafeRawPointer(bitPattern: UInt(truncating: $0)) }
    }
    guard let a = pointer("string_free"), let b = pointer("scan_new"), let c = pointer("scan_frame"),
      let d = pointer("scan_finish"), let e = pointer("scan_free"), let f = pointer("render_frame")
    else { return nil }
    stringFree = unsafeBitCast(a, to: StringFree.self)
    scanNew = unsafeBitCast(b, to: ScanNew.self)
    scanFrame = unsafeBitCast(c, to: ScanFrame.self)
    scanFinish = unsafeBitCast(d, to: ScanFinish.self)
    scanFree = unsafeBitCast(e, to: ScanFree.self)
    renderFrame = unsafeBitCast(f, to: RenderFrame.self)
  }

  private func text(_ reply: Reply?) -> String {
    guard let reply else { return "{\"ok\":false,\"error\":{\"code\":\"engine\",\"message\":\"The engine gave no answer.\"}}" }
    defer { stringFree(reply) }
    return String(cString: reply)
  }

  @discardableResult
  private func check(_ reply: Reply?) throws -> [String: Any] {
    let body = text(reply)
    let json = (try? JSONSerialization.jsonObject(with: Data(body.utf8))) as? [String: Any] ?? [:]
    if json["ok"] as? Bool == true { return json }
    let error = json["error"] as? [String: Any]
    throw MediaError(
      code: error?["code"] as? String ?? "engine", message: error?["message"] as? String ?? "The engine failed.")
  }

  func newScan(_ info: [String: Any]) throws -> UInt64 {
    let json = String(decoding: try JSONSerialization.data(withJSONObject: info), as: UTF8.self)
    guard let id = try check(scanNew(json))["scan"] as? NSNumber else {
      throw MediaError(code: "engine", message: "The engine failed.")
    }
    return id.uint64Value
  }

  func feed(_ scan: UInt64, seconds: Double, _ buffer: CVPixelBuffer) throws {
    CVPixelBufferLockBaseAddress(buffer, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
    var frame = try PgFrame(buffer)
    try check(scanFrame(scan, seconds, &frame))
  }

  /// The engine's reply as it is. Frees the scan.
  func finish(_ scan: UInt64, options: String) -> String { text(scanFinish(scan, options)) }
  func abandon(_ scan: UInt64) { scanFree(scan) }

  /// `edits` nil shows the original.
  func render(_ edits: Text?, seconds: Double, from input: CVPixelBuffer, to output: inout PgFrame) throws {
    CVPixelBufferLockBaseAddress(input, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(input, .readOnly) }
    var source = try PgFrame(input)
    try check(renderFrame(edits, seconds, &source, &output))
  }

  func render(_ edits: Text, seconds: Double, from input: CVPixelBuffer, to output: CVPixelBuffer) throws {
    CVPixelBufferLockBaseAddress(output, [])
    defer { CVPixelBufferUnlockBaseAddress(output, []) }
    var target = try PgFrame(output)
    try render(edits, seconds: seconds, from: input, to: &target)
  }
}
