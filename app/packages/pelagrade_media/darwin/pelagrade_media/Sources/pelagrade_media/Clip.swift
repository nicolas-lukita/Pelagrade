import AVFoundation
import CoreVideo
import Foundation
import VideoToolbox

/// What the app needs to know about a clip before it decodes anything.
struct Clip {
  let asset: AVURLAsset
  let video: AVAssetTrack
  let audio: AVAssetTrack?
  let stored: CGSize
  let transform: CGAffineTransform
  let fps: Double
  let duration: Double
  let bitrate: Double
  let bits: Int

  init(path: String) async throws {
    asset = AVURLAsset(url: URL(fileURLWithPath: path), options: [AVURLAssetPreferPreciseDurationAndTimingKey: true])
    guard let track = try await asset.loadTracks(withMediaType: .video).first else {
      throw MediaError(code: "unsupported_format", message: "This file has no video in it.")
    }
    video = track
    audio = try await asset.loadTracks(withMediaType: .audio).first
    let formats: [CMFormatDescription]
    let rate: Float
    let data: Float
    (stored, transform, formats) = try await track.load(.naturalSize, .preferredTransform, .formatDescriptions)
    (rate, data) = try await track.load(.nominalFrameRate, .estimatedDataRate)
    fps = Double(rate)
    bitrate = Double(data)
    duration = try await asset.load(.duration).seconds
    let details = formats.first.flatMap { CMFormatDescriptionGetExtensions($0) as? [String: Any] } ?? [:]
    bits = details[kCMFormatDescriptionExtension_BitsPerComponent as String] as? Int ?? 8
    let transfer = details[kCMFormatDescriptionExtension_TransferFunction as String] as? String
    if transfer == kCMFormatDescriptionTransferFunction_ITU_R_2100_HLG as String
      || transfer == kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ as String
    {
      throw MediaError(code: "unsupported_format", message: "HDR clips are not supported yet.")
    }
  }

  /// Quarter turns clockwise to show the stored picture upright.
  var turns: Int {
    let quarter = Int((atan2(transform.b, transform.a) / (.pi / 2)).rounded())
    return (quarter % 4 + 4) % 4
  }

  var shown: CGSize { turns % 2 == 0 ? stored : CGSize(width: stored.height, height: stored.width) }

  /// The stored size scaled down to fit, with even sides.
  func fitted(_ maxWidth: Double, _ maxHeight: Double) -> (width: Int, height: Int) {
    let box = turns % 2 == 0 ? (maxWidth, maxHeight) : (maxHeight, maxWidth)
    let scale = min(1, box.0 / stored.width, box.1 / stored.height)
    func even(_ v: Double) -> Int { max(2, Int((v * scale / 2).rounded()) * 2) }
    return (even(stored.width), even(stored.height))
  }

  func reader(from start: Double = 0, to end: Double? = nil, size: (width: Int, height: Int)? = nil, tenBit: Bool)
    throws -> (AVAssetReader, AVAssetReaderTrackOutput)
  {
    let reader = try AVAssetReader(asset: asset)
    var settings: [String: Any] = [
      kCVPixelBufferPixelFormatTypeKey as String: tenBit
        ? kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
    ]
    if let size {
      settings[kCVPixelBufferWidthKey as String] = size.width
      settings[kCVPixelBufferHeightKey as String] = size.height
    }
    let output = AVAssetReaderTrackOutput(track: video, outputSettings: settings)
    output.alwaysCopiesSampleData = false
    reader.add(output)
    reader.timeRange = Clip.range(start, end)
    return (reader, output)
  }

  static func range(_ start: Double, _ end: Double?) -> CMTimeRange {
    CMTimeRange(
      start: CMTime(seconds: start, preferredTimescale: 60000),
      end: end.map { CMTime(seconds: $0, preferredTimescale: 60000) } ?? .positiveInfinity)
  }
}

/// Decodes frames for the screen. While a clip plays, it keeps reading forward
/// instead of seeking again for every frame.
final class FrameSource {
  let path: String
  let size: (width: Int, height: Int)
  let clip: Clip
  private var reader: AVAssetReader?
  private var output: AVAssetReaderTrackOutput?
  private var last: (time: Double, buffer: CVPixelBuffer)?
  private var next: (time: Double, buffer: CVPixelBuffer)?

  init(path: String, clip: Clip, size: (width: Int, height: Int)) {
    self.path = path
    self.clip = clip
    self.size = size
  }

  private func pull() -> (time: Double, buffer: CVPixelBuffer)? {
    while let sample = output?.copyNextSampleBuffer() {
      if let buffer = CMSampleBufferGetImageBuffer(sample) {
        return (CMSampleBufferGetPresentationTimeStamp(sample).seconds, buffer)
      }
    }
    return nil
  }

  func frame(at time: Double) throws -> (time: Double, buffer: CVPixelBuffer) {
    if let last, time < last.time || time > last.time + 1 { restart() }
    if reader == nil {
      // Start a little early, so there is a frame at or before the wanted time.
      let start = max(0, min(time, clip.duration - 0.05) - 1.5 / max(1, clip.fps))
      let (r, o) = try clip.reader(from: start, size: size, tenBit: false)
      guard r.startReading() else { throw FrameSource.failure(r.error) }
      (reader, output) = (r, o)
      next = pull()
    }
    while let n = next, last == nil || n.time <= time + 0.001 {
      last = n
      next = pull()
    }
    guard let last else { throw FrameSource.failure(reader?.error) }
    return last
  }

  private func restart() {
    reader?.cancelReading()
    (reader, output, last, next) = (nil, nil, nil, nil)
  }

  deinit { reader?.cancelReading() }

  static func failure(_ error: Error?) -> MediaError {
    MediaError(code: "decode_failed", message: error?.localizedDescription ?? "This clip could not be decoded.")
  }
}

/// Reads the whole clip small and lets the engine choose the correction.
func autoClip(
  _ clip: Clip, name: String, options: String, engine: ColorEngine, stopped: () -> Bool, progress: (Double) -> Void
) throws -> String {
  let size = clip.fitted(512, 512)
  let (reader, output) = try clip.reader(size: size, tenBit: false)
  guard reader.startReading() else { throw FrameSource.failure(reader.error) }
  let scan = try engine.newScan(["name": name, "width": size.width, "height": size.height, "fps": clip.fps])
  do {
    while true {
      let more: Bool = try autoreleasepool {
        guard let sample = output.copyNextSampleBuffer() else { return false }
        if stopped() { throw MediaError.cancelled }
        if let buffer = CMSampleBufferGetImageBuffer(sample) {
          let time = CMSampleBufferGetPresentationTimeStamp(sample).seconds
          try engine.feed(scan, seconds: time, buffer)
          progress(time / max(0.1, clip.duration))
        }
        return true
      }
      if !more { break }
    }
    if reader.status == .failed { throw FrameSource.failure(reader.error) }
  } catch {
    reader.cancelReading()
    engine.abandon(scan)
    throw error
  }
  return engine.finish(scan, options: options)
}

/// Renders every frame at full size into a new file. Size, frame times and
/// rotation stay as they are, and the audio is copied.
func exportClip(
  _ clip: Clip, edits: String, from start: Double?, to end: Double?, out: String, format: String,
  engine: ColorEngine, stopped: @escaping () -> Bool, progress: (Double) -> Void
) async throws {
  let url = URL(fileURLWithPath: out)
  if FileManager.default.fileExists(atPath: out) {
    throw MediaError(code: "exists", message: "A file with this name already exists.")
  }
  let first = start ?? 0
  let length = (end ?? clip.duration) - first
  let (reader, frames) = try clip.reader(from: first, to: end, tenBit: true)
  let writer = try AVAssetWriter(outputURL: url, fileType: format == "prores" ? .mov : .mp4)
  writer.metadata = try await clip.asset.load(.metadata)

  var settings: [String: Any] = [
    AVVideoWidthKey: Int(clip.stored.width),
    AVVideoHeightKey: Int(clip.stored.height),
    AVVideoColorPropertiesKey: [
      AVVideoColorPrimariesKey: AVVideoColorPrimaries_ITU_R_709_2,
      AVVideoTransferFunctionKey: AVVideoTransferFunction_ITU_R_709_2,
      AVVideoYCbCrMatrixKey: AVVideoYCbCrMatrix_ITU_R_709_2,
    ],
  ]
  if format == "prores" {
    settings[AVVideoCodecKey] = AVVideoCodecType.proRes422HQ
  } else {
    settings[AVVideoCodecKey] = AVVideoCodecType.hevc
    // A little above the source, because this is a second encoding.
    let pixels = Double(clip.stored.width) * Double(clip.stored.height)
    let floor: Double = 20_000_000 * pixels / 2_073_600  // 20 Mbit/s at 1920 x 1080
    let bitrate: Double = max(clip.bitrate * 1.2, floor)
    let compression: [String: Any] = [
      AVVideoAverageBitRateKey: Int(bitrate),
      AVVideoProfileLevelKey: kVTProfileLevel_HEVC_Main10_AutoLevel as String,
      AVVideoExpectedSourceFrameRateKey: Int(clip.fps.rounded()),
    ]
    settings[AVVideoCompressionPropertiesKey] = compression
  }
  let video = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
  video.expectsMediaDataInRealTime = false
  video.transform = clip.transform
  let adaptor = AVAssetWriterInputPixelBufferAdaptor(
    assetWriterInput: video,
    sourcePixelBufferAttributes: [
      kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange,
      kCVPixelBufferWidthKey as String: Int(clip.stored.width),
      kCVPixelBufferHeightKey as String: Int(clip.stored.height),
      kCVPixelBufferIOSurfacePropertiesKey as String: [String: Any](),
    ])
  writer.add(video)

  var sound: (AVAssetReader, AVAssetReaderTrackOutput, AVAssetWriterInput)?
  if let track = clip.audio {
    let hint = try await track.load(.formatDescriptions).first
    let input = AVAssetWriterInput(mediaType: .audio, outputSettings: nil, sourceFormatHint: hint)
    guard writer.canAdd(input) else {
      throw MediaError(code: "audio", message: "The sound of this clip does not fit in the chosen format. Try ProRes.")
    }
    writer.add(input)
    let audioReader = try AVAssetReader(asset: clip.asset)
    let output = AVAssetReaderTrackOutput(track: track, outputSettings: nil)
    audioReader.add(output)
    audioReader.timeRange = Clip.range(first, end)
    sound = (audioReader, output, input)
  }

  guard reader.startReading() else { throw FrameSource.failure(reader.error) }
  guard writer.startWriting() else { throw writeFailure(writer) }
  writer.startSession(atSourceTime: CMTime(seconds: first, preferredTimescale: 60000))

  // The writer interleaves both tracks, so each needs its own thread.
  let audioDone = DispatchGroup()
  if let (audioReader, output, input) = sound {
    audioReader.startReading()
    audioDone.enter()
    DispatchQueue.global(qos: .userInitiated).async {
      while writer.status == .writing, !stopped(), let sample = output.copyNextSampleBuffer() {
        waitUntilReady(input, writer, stopped)
        if writer.status != .writing || !input.append(sample) { break }
      }
      input.markAsFinished()
      audioDone.leave()
    }
  }

  let text = strdup(edits)!
  defer { free(text) }
  do {
    while true {
      let more: Bool = try autoreleasepool {
        guard let sample = frames.copyNextSampleBuffer() else { return false }
        if stopped() { throw MediaError.cancelled }
        guard let source = CMSampleBufferGetImageBuffer(sample) else { return true }
        let time = CMSampleBufferGetPresentationTimeStamp(sample)
        guard let pool = adaptor.pixelBufferPool else { throw writeFailure(writer) }
        var made: CVPixelBuffer?
        CVPixelBufferPoolCreatePixelBuffer(nil, pool, &made)
        guard let target = made else {
          throw MediaError(code: "memory", message: "There is not enough memory for this clip.")
        }
        try engine.render(text, seconds: time.seconds, from: source, to: target)
        waitUntilReady(video, writer, stopped)
        if stopped() { throw MediaError.cancelled }
        guard adaptor.append(target, withPresentationTime: time) else { throw writeFailure(writer) }
        progress((time.seconds - first) / max(0.1, length))
        return true
      }
      if !more { break }
    }
    if reader.status == .failed { throw FrameSource.failure(reader.error) }
    video.markAsFinished()
    await finished(audioDone)
    if let sound, sound.0.status == .failed { throw FrameSource.failure(sound.0.error) }
    await writer.finishWriting()
    if writer.status != .completed { throw writeFailure(writer) }
  } catch {
    reader.cancelReading()
    if writer.status == .writing {
      video.markAsFinished()
      writer.cancelWriting()
    }
    await finished(audioDone)
    try? FileManager.default.removeItem(at: url)
    throw error
  }
}

private func finished(_ group: DispatchGroup) async {
  await withCheckedContinuation { done in group.notify(queue: .global()) { done.resume() } }
}

private func waitUntilReady(_ input: AVAssetWriterInput, _ writer: AVAssetWriter, _ stopped: () -> Bool) {
  while !input.isReadyForMoreMediaData, writer.status == .writing, !stopped() { usleep(2000) }
}

private func writeFailure(_ writer: AVAssetWriter) -> MediaError {
  MediaError(code: "encode_failed", message: writer.error?.localizedDescription ?? "The clip could not be written.")
}
