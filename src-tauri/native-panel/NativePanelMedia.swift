import AppKit
import ImageIO

// The disk thumbnails are produced by Rust. This loader owns only bounded decoded
// surfaces. No full-image Data/base64 copies, image-name global cache, or WebKit.
@MainActor
final class PanelMedia {
  private struct Entry {
    let image: NSImage
    let bytes: Int
  }
  private var images: [String: Entry] = [:]
  private var order: [String] = []
  private var bytes = 0
  private let limit = 16 * 1024 * 1024
  var changed: (() -> Void)?
  private var generation = 0
  private var pending: [String: [(NSImage?) -> Void]] = [:]
  private let queue: OperationQueue = {
    let value = OperationQueue()
    value.maxConcurrentOperationCount = 2
    value.qualityOfService = .userInitiated
    return value
  }()
  func load(_ path: String, pixels: Int, completion: @escaping (NSImage?) -> Void) {
    guard !path.isEmpty else {
      completion(nil)
      return
    }
    let key = "\(pixels):\(path)"
    if let value = images[key] {
      order.removeAll { $0 == key }
      order.append(key)
      completion(value.image)
      return
    }
    if pending[key] != nil {
      pending[key]?.append(completion)
      return
    }
    pending[key] = [completion]
    let epoch = generation
    queue.addOperation { [weak self] in
      let image: CGImage? = autoreleasepool {
        guard
          let source = CGImageSourceCreateWithURL(
            URL(fileURLWithPath: path) as CFURL,
            [kCGImageSourceShouldCache: false] as CFDictionary)
        else { return nil }
        return CGImageSourceCreateThumbnailAtIndex(
          source, 0,
          [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: pixels,
            kCGImageSourceShouldCacheImmediately: true,
          ] as CFDictionary)
      }
      DispatchQueue.main.async { [weak self] in
        guard let self, self.generation == epoch else { return }
        let callbacks = self.pending.removeValue(forKey: key) ?? []
        let value = image.map {
          NSImage(cgImage: $0, size: NSSize(width: $0.width, height: $0.height))
        }
        if let image, let value {
          let size = image.bytesPerRow * image.height
          if size <= self.limit {
            while self.bytes + size > self.limit || self.order.count >= 48,
              let oldest = self.order.first
            {
              self.order.removeFirst()
              if let entry = self.images.removeValue(forKey: oldest) { self.bytes -= entry.bytes }
            }
            self.images[key] = Entry(image: value, bytes: size)
            self.order.append(key)
            self.bytes += size
          }
        }
        for callback in callbacks { callback(value) }
        self.changed?()
      }
    }
  }
  func clear() {
    generation &+= 1
    queue.cancelAllOperations()
    pending.removeAll()
    images.removeAll()
    order.removeAll()
    bytes = 0
  }
  var decodedBytes: Int { bytes }
}

// 全局单活跃 GIF 后台串行帧解码器：
// 将 CGImageSourceCreateWithURL 与 CGImageSourceGetCount 完全移出 @MainActor 主线程，
// 所有开源与逐帧解码在后台串行队列执行，每步核验原子代次（epoch），过期在途帧直接丢弃。
@MainActor
final class PanelGIF {
  private final class SharedEpoch: @unchecked Sendable {
    private let lock = NSLock()
    private var value = 0
    var current: Int {
      lock.lock()
      defer { lock.unlock() }
      return value
    }
    @discardableResult
    func bump() -> Int {
      lock.lock()
      defer { lock.unlock() }
      value &+= 1
      return value
    }
  }

  private final class WorkerSource: @unchecked Sendable {
    var source: CGImageSource?
    var count = 0
  }

  private let epochBox = SharedEpoch()
  private let worker = WorkerSource()
  private var timer: Timer?
  private var activeEpoch = 0
  private let queue = DispatchQueue(label: "vpaste.native.gif", qos: .userInitiated)

  func stop() {
    activeEpoch = epochBox.bump()
    timer?.invalidate()
    timer = nil
    let worker = self.worker
    let epoch = activeEpoch
    let epochBox = self.epochBox
    // 在后台串行队列按代次清理已打开的 CGImageSource，避免跨线程竞争并立即释放句柄。
    queue.async {
      guard epochBox.current == epoch else { return }
      worker.source = nil
      worker.count = 0
    }
  }

  func start(
    path: String,
    pixels: Int,
    update: @escaping @MainActor (NSImage) -> Void,
    onFailure: (@MainActor () -> Void)? = nil
  ) {
    stop()
    guard !path.isEmpty else {
      onFailure?()
      return
    }
    let epoch = activeEpoch
    let epochBox = self.epochBox
    let worker = self.worker
    // 后台串行队列开源并读取帧数，杜绝主线程磁盘 I/O 与头解析卡顿。
    queue.async { [weak self] in
      guard epochBox.current == epoch else { return }
      let opened: (CGImageSource, Int)? = autoreleasepool {
        guard
          let source = CGImageSourceCreateWithURL(
            URL(fileURLWithPath: path) as CFURL,
            [kCGImageSourceShouldCache: false] as CFDictionary)
        else { return nil }
        let count = CGImageSourceGetCount(source)
        guard count > 1 else { return nil }
        return (source, count)
      }
      guard epochBox.current == epoch else { return }
      guard let (source, count) = opened else {
        worker.source = nil
        worker.count = 0
        // 开源失败或帧数不足（例如副本被清理/降级单帧）：回主线程通知协调器立即退出等待态。
        DispatchQueue.main.async { [weak self] in
          MainActor.assumeIsolated {
            guard let self, self.activeEpoch == epoch else { return }
            self.stop()
            onFailure?()
          }
        }
        return
      }
      worker.source = source
      worker.count = count
      self?.decodeFrameOnQueue(
        frame: 0, epoch: epoch, pixels: pixels, update: update, onFailure: onFailure)
    }
  }

  nonisolated private func decodeFrameOnQueue(
    frame: Int,
    epoch: Int,
    pixels: Int,
    update: @escaping @MainActor (NSImage) -> Void,
    onFailure: (@MainActor () -> Void)?
  ) {
    guard epochBox.current == epoch, let source = worker.source, worker.count > 1 else { return }
    let nextFrame = (frame + 1) % worker.count
    let result: (CGImage?, Double) = autoreleasepool {
      let properties = CGImageSourceCopyPropertiesAtIndex(source, frame, nil) as? [CFString: Any]
      let gif = properties?[kCGImagePropertyGIFDictionary] as? [CFString: Any]
      let delay =
        (gif?[kCGImagePropertyGIFUnclampedDelayTime] as? Double)
        ?? (gif?[kCGImagePropertyGIFDelayTime] as? Double) ?? 0.1
      let image = CGImageSourceCreateThumbnailAtIndex(
        source, frame,
        [
          kCGImageSourceCreateThumbnailFromImageAlways: true,
          kCGImageSourceThumbnailMaxPixelSize: pixels,
          kCGImageSourceShouldCache: false,
        ] as CFDictionary)
      return (image, max(0.02, delay))
    }
    guard epochBox.current == epoch else { return }
    let cgImage = result.0
    let delay = result.1
    // 首帧解码失败直接停机回调，避免卡片长期停留在无帧空白等待态。
    if frame == 0 && cgImage == nil {
      worker.source = nil
      worker.count = 0
      DispatchQueue.main.async { [weak self] in
        MainActor.assumeIsolated {
          guard let self, self.activeEpoch == epoch else { return }
          self.stop()
          onFailure?()
        }
      }
      return
    }
    DispatchQueue.main.async { [weak self] in
      MainActor.assumeIsolated {
        guard let self, self.activeEpoch == epoch else { return }
        if let cgImage {
          update(NSImage(cgImage: cgImage, size: NSSize(width: cgImage.width, height: cgImage.height)))
        }
        // update 回调内可能因目标视图失效立即触发 stop() 递增 activeEpoch，调度下一帧前必须二次校验！
        guard self.activeEpoch == epoch else { return }
        self.timer = Timer.scheduledTimer(withTimeInterval: delay, repeats: false) {
          [weak self] _ in
          MainActor.assumeIsolated {
            guard let self, self.activeEpoch == epoch else { return }
            self.queue.async { [weak self] in
              self?.decodeFrameOnQueue(
                frame: nextFrame, epoch: epoch, pixels: pixels, update: update, onFailure: onFailure)
            }
          }
        }
      }
    }
  }
}

// 鼠键彻底隔离的焦点仲裁器（红线 05）：
// 独立保存键盘选中与真实移动悬停项，改权前先验位移超 2pt 阈值滤除静止重挂与亚像素抖动，移出后回落键选卡。
struct PanelGifFocusArbiter {
  static let pointerMoveThresholdSquared: CGFloat = 4.0

  private(set) var keyboardSelectedHash: String?
  private(set) var hoveredHash: String?
  private(set) var keyboardSuppressesPointer = false
  private var lastPointerLocation: NSPoint?

  var resolvedHash: String? {
    (!keyboardSuppressesPointer ? hoveredHash : nil) ?? keyboardSelectedHash
  }

  mutating func setKeyboardSelection(_ hash: String?, suppressPointer: Bool) {
    keyboardSelectedHash = (hash?.isEmpty == false) ? hash : nil
    if suppressPointer {
      keyboardSuppressesPointer = true
      hoveredHash = nil
    }
  }

  // mouseEntered（含列表重挂或静止鼠标）绝不解除键盘抑制或抢夺播放权。
  mutating func notePointerEntered(at location: NSPoint? = nil) {
    if let location, lastPointerLocation == nil {
      lastPointerLocation = location
    }
  }

  // 仅当发生 >= 2pt 的真实位移时解除键盘抑制并更新 hoveredHash，且绝不覆盖 keyboardSelectedHash。
  @discardableResult
  mutating func notePointerMoved(to hash: String, at location: NSPoint) -> Bool {
    guard !hash.isEmpty else { return false }
    if let previous = lastPointerLocation {
      let dx = location.x - previous.x
      let dy = location.y - previous.y
      let movedEnough = (dx * dx + dy * dy) >= Self.pointerMoveThresholdSquared
      if !movedEnough {
        return false
      }
      lastPointerLocation = location
      keyboardSuppressesPointer = false
      hoveredHash = hash
      return true
    }
    lastPointerLocation = location
    if keyboardSuppressesPointer {
      // 键盘抑制期间首次仅建立坐标基线，需后续真实位移才解除抑制。
      return false
    }
    hoveredHash = hash
    return true
  }

  mutating func notePointerExited(hash: String? = nil) {
    if hash == nil || hoveredHash == hash {
      hoveredHash = nil
    }
  }

  mutating func resetPointer(clearBaseline: Bool = false) {
    hoveredHash = nil
    if clearBaseline {
      lastPointerLocation = nil
    }
  }
}

// 预览窗全生命周期阻断真相源门控（红线 05）：
// 仅采信 Rust 侧真实 preview-visibility / preview-focused / preview-pdf 事件；
// 严禁在无预览窗时因方向键 selection 提前锁死，也严禁在 hover-dismiss 时误解锁仍然可见的手动/固定预览窗。
struct PanelGifPreviewVisibilityGate: Equatable {
  private(set) var previewWindowVisible = false
  private(set) var pdfWindowVisible = false

  var isBlocked: Bool {
    previewWindowVisible || pdfWindowVisible
  }

  mutating func applyPreviewVisibility(_ visible: Bool) {
    previewWindowVisible = visible
    if !visible {
      pdfWindowVisible = false
    }
  }

  mutating func applyPreviewFocused() {
    previewWindowVisible = true
  }

  mutating func applyPdfWindow(_ visible: Bool) {
    pdfWindowVisible = visible
    if visible {
      previewWindowVisible = true
    }
  }

  // 预览驱动外发消息（selection / hover-dismiss / preview）本身不代表窗口真实显隐，不得擅自改写阻断态。
  mutating func notePreviewDriverSend(operation: String, mode: String?) {
    _ = operation
    _ = mode
  }

  mutating func reset() {
    previewWindowVisible = false
    pdfWindowVisible = false
  }
}

// 全主面板唯一的单活跃 GIF 焦点播放协调器（裁决 ⑥.7 & 红线 05/06）：
// 统一托管 140ms 防抖、(sessionId, viewEpoch, hash, path) 令牌校验与最多 1 张播放硬顶。
@MainActor
final class PanelGifCoordinator {
  struct Target: Equatable {
    let hash: String
    let path: String
    let pixels: Int
  }

  static let defaultDebounceDelay: TimeInterval = 0.14

  private let gif: PanelGIF?
  private let schedule: (TimeInterval, DispatchWorkItem) -> Void
  private let startPlayback:
    (
      String, Int, @escaping @MainActor (NSImage) -> Void, @escaping @MainActor () -> Void
    ) -> Void
  private let stopPlayback: () -> Void
  private var debounceWork: DispatchWorkItem?
  private var sessionId: UInt64 = 0
  private var viewEpoch: UInt64 = 1
  private var loadSeq: UInt64 = 0
  private var pendingTarget: Target?
  private var loadingTarget: Target?
  private var playingTarget: Target?
  private weak var activeView: PanelCardView?

  init(
    schedule: @escaping (TimeInterval, DispatchWorkItem) -> Void = { delay, work in
      DispatchQueue.main.asyncAfter(deadline: .now() + delay, execute: work)
    },
    startPlayback: (
      (
        String, Int, @escaping @MainActor (NSImage) -> Void, @escaping @MainActor () -> Void
      ) -> Void
    )? = nil,
    stopPlayback: (() -> Void)? = nil
  ) {
    self.schedule = schedule
    if let startPlayback, let stopPlayback {
      self.gif = nil
      self.startPlayback = startPlayback
      self.stopPlayback = stopPlayback
    } else {
      let player = PanelGIF()
      self.gif = player
      self.startPlayback = { path, pixels, update, onFailure in
        player.start(path: path, pixels: pixels, update: update, onFailure: onFailure)
      }
      self.stopPlayback = {
        player.stop()
      }
    }
  }

  var activeHash: String? { playingTarget?.hash ?? loadingTarget?.hash ?? pendingTarget?.hash }
  var isPlaying: Bool { playingTarget != nil }
  var isLoading: Bool { loadingTarget != nil && playingTarget == nil }
  var isPendingDebounce: Bool { pendingTarget != nil && loadingTarget == nil && playingTarget == nil }
  var playingCount: Int { playingTarget == nil ? 0 : 1 }

  func update(target: Target?, view: PanelCardView?, allowed: Bool) {
    guard allowed, let target, let view, !target.hash.isEmpty, !target.path.isEmpty,
      view.canDisplayGifPlayback
    else {
      stop(bumpEpoch: false)
      return
    }
    // 目标卡片与路径、视图均未变化且已在防抖、首帧加载或播放中，保持当前状态避免重复重置 140ms 计时器。
    if activeView === view && (playingTarget == target || loadingTarget == target || pendingTarget == target) {
      return
    }
    // 切换目标时先 0ms 停止旧卡并还原旧卡静态首帧海报。
    stop(bumpEpoch: false)
    pendingTarget = target
    activeView = view
    let epoch = viewEpoch
    let seq = loadSeq
    let hash = target.hash
    let path = target.path
    let pixels = target.pixels
    let work = DispatchWorkItem { [weak self, weak view] in
      MainActor.assumeIsolated {
        guard let self, let view else { return }
        guard self.viewEpoch == epoch, self.loadSeq == seq,
          self.pendingTarget == target, self.activeView === view,
          view.card?.hash == hash, view.canDisplayGifPlayback
        else {
          return
        }
        self.debounceWork = nil
        self.pendingTarget = nil
        // 首帧真正送达主线程前仅处于 loadingTarget 等待态，严禁提前将视图置为 isPlayingGif = true。
        self.loadingTarget = target
        self.startPlayback(
          path,
          pixels,
          { [weak self, weak view] frame in
            guard let self, let view else { return }
            guard self.viewEpoch == epoch, self.loadSeq == seq,
              (self.loadingTarget == target || self.playingTarget == target),
              self.activeView === view
            else { return }
            // 若 Loading 期间静帧失败或卡片已换卡导致视图失去播放资格，必须立即停机清理后台解码器，严禁放任定时解码。
            guard view.card?.hash == hash, view.canDisplayGifPlayback else {
              self.stop(bumpEpoch: false)
              return
            }
            self.loadingTarget = nil
            self.playingTarget = target
            view.applyGifFrame(frame, forHash: hash)
          },
          { [weak self, weak view] in
            guard let self, let view else { return }
            guard self.viewEpoch == epoch, self.loadSeq == seq,
              (self.loadingTarget == target || self.playingTarget == target),
              self.activeView === view
            else { return }
            self.stop(bumpEpoch: false)
          })
      }
    }
    debounceWork = work
    schedule(Self.defaultDebounceDelay, work)
  }

  func stop(bumpEpoch: Bool = false) {
    loadSeq &+= 1
    if bumpEpoch {
      viewEpoch &+= 1
      sessionId &+= 1
    }
    debounceWork?.cancel()
    debounceWork = nil
    pendingTarget = nil
    loadingTarget = nil
    playingTarget = nil
    stopPlayback()
    if let view = activeView {
      // 0ms 同步退出动图态并将视图还原为缓存的静态首帧 posterImage（或延迟的失败占位）。
      view.endGifPlayback()
    }
    activeView = nil
  }

  func stopIfOwning(hash: String) {
    if activeHash == hash {
      stop(bumpEpoch: false)
    }
  }
}
