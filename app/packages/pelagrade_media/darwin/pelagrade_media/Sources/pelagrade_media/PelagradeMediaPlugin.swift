import AVFoundation
import Accelerate
import Foundation

#if os(iOS)
  import Flutter
  import PhotosUI
  import UIKit
#else
  import FlutterMacOS
#endif

public class PelagradeMediaPlugin: NSObject, FlutterPlugin {
  private let channel: FlutterMethodChannel
  private var engine: ColorEngine?
  private let previews = DispatchQueue(label: "pelagrade.previews", qos: .userInteractive)
  private var source: FrameSource?  // only touched on `previews`
  private let lock = NSLock()
  private var running = Set<Int>()
  private var cancelled = Set<Int>()
  #if os(iOS)
    private var picker: PhotoPicker?
  #endif

  init(_ channel: FlutterMethodChannel) { self.channel = channel }

  public static func register(with registrar: FlutterPluginRegistrar) {
    #if os(iOS)
      let messenger = registrar.messenger()
    #else
      let messenger = registrar.messenger
    #endif
    let channel = FlutterMethodChannel(name: "pelagrade/media", binaryMessenger: messenger)
    registrar.addMethodCallDelegate(PelagradeMediaPlugin(channel), channel: channel)
  }

  public func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    let a = call.arguments as? [String: Any] ?? [:]
    switch call.method {
    case "init":
      engine = ColorEngine(addresses: a as? [String: NSNumber] ?? [:])
      result(nil)
    case "pick":
      #if os(iOS)
        picker = PhotoPicker(folder: a["folder"] as? String ?? "") { [weak self] outcome in
          self?.picker = nil
          PelagradeMediaPlugin.send(outcome, result)
        }
        picker?.show()
      #else
        result(FlutterMethodNotImplemented)
      #endif
    case "cancel":
      lock.withLock { if let job = a["job"] as? Int, running.contains(job) { cancelled.insert(job) } }
      result(nil)
    case "clipInfo":
      answer(result) { _ in
        let clip = try await Clip(path: a["path"] as? String ?? "")
        return [
          "width": Int(clip.shown.width), "height": Int(clip.shown.height), "fps": clip.fps,
          "duration": clip.duration, "bits": clip.bits, "has_audio": clip.audio != nil,
        ]
      }
    case "clipFrame":
      answer(result) { engine in try await self.frame(a, engine) }
    case "clipAuto":
      job(a, result) { engine, stopped, progress in
        let path = a["path"] as? String ?? ""
        return try autoClip(
          try await Clip(path: path), name: (path as NSString).lastPathComponent,
          options: a["options"] as? String ?? "{}", engine: engine, stopped: stopped, progress: progress)
      }
    case "clipExport":
      job(a, result) { engine, stopped, progress in
        let clip = try await Clip(path: a["path"] as? String ?? "")
        let out = a["out"] as? String ?? ""
        try await exportClip(
          clip, edits: a["edits"] as? String ?? "", from: a["start"] as? Double, to: a["end"] as? Double, out: out,
          format: a["format"] as? String ?? "hevc", engine: engine, stopped: stopped, progress: progress)
        let bytes = (try? FileManager.default.attributesOfItem(atPath: out)[.size] as? Int) ?? 0
        let reply: [String: Any] = [
          "ok": true, "path": out, "width": Int(clip.shown.width), "height": Int(clip.shown.height), "bytes": bytes,
        ]
        return String(decoding: try JSONSerialization.data(withJSONObject: reply), as: UTF8.self)
      }
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private static func send(_ outcome: Result<Any?, Error>, _ result: @escaping FlutterResult) {
    DispatchQueue.main.async {
      switch outcome {
      case .success(let value): result(value)
      case .failure(let error as MediaError):
        result(FlutterError(code: error.code, message: error.message, details: nil))
      case .failure(let error):
        result(FlutterError(code: "media", message: error.localizedDescription, details: nil))
      }
    }
  }

  private func answer(_ result: @escaping FlutterResult, _ work: @escaping (ColorEngine) async throws -> Any?) {
    guard let engine else {
      return result(FlutterError(code: "engine", message: "The engine is not loaded.", details: nil))
    }
    Task.detached(priority: .userInitiated) {
      do {
        PelagradeMediaPlugin.send(.success(try await work(engine)), result)
      } catch {
        PelagradeMediaPlugin.send(.failure(error), result)
      }
    }
  }

  private func job(
    _ a: [String: Any], _ result: @escaping FlutterResult,
    _ work: @escaping (ColorEngine, @escaping () -> Bool, @escaping (Double) -> Void) async throws -> String
  ) {
    let id = a["job"] as? Int ?? 0
    lock.withLock { _ = running.insert(id) }
    keepAwake(true)
    var last = 0.0
    answer(result) { engine in
      defer {
        self.lock.withLock {
          self.running.remove(id)
          self.cancelled.remove(id)
        }
        self.keepAwake(false)
      }
      return try await work(
        engine,
        { self.lock.withLock { self.cancelled.contains(id) } },
        { value in
          guard value - last > 0.005 else { return }
          last = value
          DispatchQueue.main.async {
            self.channel.invokeMethod("progress", arguments: ["job": id, "value": value])
          }
        })
    }
  }

  /// iOS stops video work when the screen locks.
  private func keepAwake(_ on: Bool) {
    #if os(iOS)
      DispatchQueue.main.async {
        let busy = self.lock.withLock { !self.running.isEmpty }
        UIApplication.shared.isIdleTimerDisabled = on || busy
      }
    #endif
  }

  private func frame(_ a: [String: Any], _ engine: ColorEngine) async throws -> Any? {
    let path = a["path"] as? String ?? ""
    let clip = try await Clip(path: path)
    let size = clip.fitted(a["maxWidth"] as? Double ?? 1920, a["maxHeight"] as? Double ?? 1920)
    return try await withCheckedThrowingContinuation { done in
      previews.async {
        done.resume(
          with: Result {
            if self.source?.path != path || self.source!.size != size {
              self.source = FrameSource(path: path, clip: clip, size: size)
            }
            let (time, buffer) = try self.source!.frame(at: a["time"] as? Double ?? 0)
            let (w, h) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer))
            var pixels = Data(count: w * h * 4)
            try pixels.withUnsafeMutableBytes { bytes in
              var target = PgFrame(rgba: bytes.bindMemory(to: UInt8.self).baseAddress!, width: w, height: h)
              if let edits = a["edits"] as? String {
                try edits.withCString { try engine.render($0, seconds: time, from: buffer, to: &target) }
              } else {
                try engine.render(nil, seconds: time, from: buffer, to: &target)
              }
            }
            let turned = turn(pixels, w, h, clip.turns)
            let swap = clip.turns % 2 == 1
            return ["bytes": FlutterStandardTypedData(bytes: turned), "width": swap ? h : w, "height": swap ? w : h]
          })
      }
    }
  }
}

/// Rotates RGBA pixels clockwise by quarter turns.
func turn(_ pixels: Data, _ w: Int, _ h: Int, _ turns: Int) -> Data {
  if turns == 0 { return pixels }
  let swap = turns % 2 == 1
  var out = Data(count: pixels.count)
  out.withUnsafeMutableBytes { target in
    pixels.withUnsafeBytes { source in
      var from = vImage_Buffer(
        data: UnsafeMutableRawPointer(mutating: source.baseAddress!), height: vImagePixelCount(h),
        width: vImagePixelCount(w), rowBytes: w * 4)
      var to = vImage_Buffer(
        data: target.baseAddress!, height: vImagePixelCount(swap ? w : h), width: vImagePixelCount(swap ? h : w),
        rowBytes: (swap ? h : w) * 4)
      // vImage counts quarter turns the other way round.
      _ = vImageRotate90_ARGB8888(&from, &to, UInt8(4 - turns), [0, 0, 0, 0], vImage_Flags(kvImageNoFlags))
    }
  }
  return out
}

#if os(iOS)
  /// The system photo picker. It needs no permission and hands over the original files.
  final class PhotoPicker: NSObject, PHPickerViewControllerDelegate, UIAdaptivePresentationControllerDelegate {
    private let folder: URL
    private let done: (Result<Any?, Error>) -> Void

    init(folder: String, done: @escaping (Result<Any?, Error>) -> Void) {
      self.folder = URL(fileURLWithPath: folder)
      self.done = done
    }

    func show() {
      var setup = PHPickerConfiguration()
      setup.selectionLimit = 0
      setup.filter = .any(of: [.images, .videos])
      setup.preferredAssetRepresentationMode = .current
      let picker = PHPickerViewController(configuration: setup)
      picker.delegate = self
      picker.presentationController?.delegate = self
      let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
      var top = scene?.windows.first(where: \.isKeyWindow)?.rootViewController
      while let next = top?.presentedViewController { top = next }
      guard let top else {
        return done(.failure(MediaError(code: "picker", message: "The photo picker could not be opened.")))
      }
      top.present(picker, animated: true)
    }

    func presentationControllerDidDismiss(_: UIPresentationController) { done(.success([String]())) }

    func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
      picker.dismiss(animated: true)
      let group = DispatchGroup()
      let lock = NSLock()
      var paths = [String?](repeating: nil, count: results.count)
      var failure: Error?
      for (i, item) in results.enumerated() {
        let types = item.itemProvider.registeredTypeIdentifiers.compactMap { UTType($0) }
        guard let type = types.first(where: { $0.conforms(to: .movie) }) ?? types.first(where: { $0.conforms(to: .image) })
        else { continue }
        group.enter()
        item.itemProvider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
          defer { group.leave() }
          do {
            guard let url else {
              throw error ?? MediaError(code: "picker", message: "A file could not be read from the library.")
            }
            let copy = try self.keep(url, type)
            lock.withLock { paths[i] = copy }
          } catch {
            lock.withLock { failure = error }
          }
        }
      }
      group.notify(queue: .main) {
        let found = paths.compactMap { $0 }
        if found.isEmpty, let failure { self.done(.failure(failure)) } else { self.done(.success(found)) }
      }
    }

    private func keep(_ url: URL, _ type: UTType) throws -> String {
      try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
      let heic = type.conforms(to: .heic) || type.conforms(to: .heif)
      let base = url.deletingPathExtension().lastPathComponent
      let end = heic ? "jpg" : url.pathExtension
      let target = lockedName(base, end)
      if heic {
        // The engine reads no HEIC. This keeps the size, metadata and color profile.
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
          let output = CGImageDestinationCreateWithURL(target as CFURL, UTType.jpeg.identifier as CFString, 1, nil)
        else { throw MediaError(code: "unsupported_format", message: "\(url.lastPathComponent) could not be read.") }
        let options = [kCGImageDestinationLossyCompressionQuality: 1.0] as CFDictionary
        CGImageDestinationAddImageFromSource(output, source, CGImageSourceGetPrimaryImageIndex(source), options)
        guard CGImageDestinationFinalize(output) else {
          throw MediaError(code: "unsupported_format", message: "\(url.lastPathComponent) could not be converted.")
        }
      } else {
        try FileManager.default.copyItem(at: url, to: target)
      }
      return target.path
    }

    /// Each file gets its own folder, so names are kept and never collide.
    private func lockedName(_ base: String, _ end: String) -> URL {
      let own = folder.appendingPathComponent(UUID().uuidString.prefix(8).lowercased())
      try? FileManager.default.createDirectory(at: own, withIntermediateDirectories: true)
      return own.appendingPathComponent(base).appendingPathExtension(end)
    }
  }
#endif
