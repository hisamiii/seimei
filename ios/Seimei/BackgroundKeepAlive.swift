import AVFoundation
import Foundation

/// Optional silent mixed audio keep-alive so SSE can update the Dynamic Island while backgrounded.
/// Never touches MPNowPlayingInfoCenter and mixes with other audio so music apps keep playing.
@MainActor
final class BackgroundKeepAlive {
    static let maxDuration: TimeInterval = 60 * 60
    /// Non-zero volume prevents iOS from treating the player as muted and suspending the process.
    private static let playbackVolume: Float = 0.01

    private(set) var isActive = false
    private var player: AVAudioPlayer?
    private var timeoutTask: Task<Void, Never>?
    private var observers: [NSObjectProtocol] = []

    /// Starts or primes silent mixed playback; arms the background budget only when requested.
    func start(armTimeout: Bool = false, onTimeout: (@MainActor () -> Void)? = nil) {
        if isActive {
            ensurePlaying()
            if armTimeout && timeoutTask == nil {
                scheduleTimeout(onTimeout: onTimeout)
            }
            return
        }
        let session = AVAudioSession.sharedInstance()
        do {
            try configureAndActivateSession(session)
            let audioPlayer = try makePlayer()
            guard audioPlayer.play() else {
                try? session.setActive(false, options: [.notifyOthersOnDeactivation])
                return
            }
            player = audioPlayer
            isActive = true
            installObservers()
            if armTimeout {
                scheduleTimeout(onTimeout: onTimeout)
            }
        } catch {
            stop()
        }
    }

    /// Arms the background duration cap once when entering background, starting playback if not yet primed.
    func enterBackground(onTimeout: (@MainActor () -> Void)? = nil) {
        if isActive {
            ensurePlaying()
            if timeoutTask == nil {
                scheduleTimeout(onTimeout: onTimeout)
            }
            return
        }
        start(armTimeout: true, onTimeout: onTimeout)
    }

    /// Cancels the background duration cap while foregrounded without tearing down a primed session.
    func disarmTimeout() {
        timeoutTask?.cancel()
        timeoutTask = nil
    }

    /// Re-activates the audio session and restarts the silent player if iOS paused or invalidated it.
    func ensurePlaying() {
        guard isActive else { return }
        if let player, player.isPlaying { return }
        let session = AVAudioSession.sharedInstance()
        do {
            try configureAndActivateSession(session)
            if let existing = player {
                if existing.play() { return }
            }
            let fresh = try makePlayer()
            if fresh.play() {
                player = fresh
            }
        } catch {
            // Keep isActive true so interruption-end or the next sync tick can resume playback.
        }
    }

    func stop() {
        timeoutTask?.cancel()
        timeoutTask = nil
        for observer in observers {
            NotificationCenter.default.removeObserver(observer)
        }
        observers.removeAll()
        player?.stop()
        player = nil
        let wasActive = isActive
        isActive = false
        if wasActive {
            try? AVAudioSession.sharedInstance().setActive(false, options: [.notifyOthersOnDeactivation])
        }
    }

    private func configureAndActivateSession(_ session: AVAudioSession) throws {
        try session.setCategory(.playback, mode: .default, options: [.mixWithOthers])
        try session.setActive(true)
    }

    private func makePlayer() throws -> AVAudioPlayer {
        let audioPlayer = try AVAudioPlayer(data: Self.silentWavData, fileTypeHint: AVFileType.wav.rawValue)
        audioPlayer.numberOfLoops = -1
        audioPlayer.volume = Self.playbackVolume
        audioPlayer.prepareToPlay()
        return audioPlayer
    }

    private func scheduleTimeout(onTimeout: (@MainActor () -> Void)?) {
        timeoutTask?.cancel()
        timeoutTask = Task { [weak self] in
            do {
                try await Task.sleep(for: .seconds(Self.maxDuration))
            } catch {
                return
            }
            guard let self, !Task.isCancelled, self.isActive else { return }
            self.stop()
            onTimeout?()
        }
    }

    private func installObservers() {
        let center = NotificationCenter.default
        let session = AVAudioSession.sharedInstance()

        let interruption = center.addObserver(
            forName: AVAudioSession.interruptionNotification,
            object: session,
            queue: nil
        ) { [weak self] notification in
            let rawType = notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
            let type = rawType.flatMap(AVAudioSession.InterruptionType.init(rawValue:))
            Task { @MainActor [weak self] in
                guard let self, self.isActive, type == .ended else { return }
                self.ensurePlaying()
            }
        }

        let routeChange = center.addObserver(
            forName: AVAudioSession.routeChangeNotification,
            object: session,
            queue: nil
        ) { [weak self] notification in
            let rawReason = notification.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt
            let reason = rawReason.flatMap(AVAudioSession.RouteChangeReason.init(rawValue:))
            Task { @MainActor [weak self] in
                guard let self, self.isActive else { return }
                if reason == .oldDeviceUnavailable || self.player?.isPlaying != true {
                    self.ensurePlaying()
                }
            }
        }

        let mediaReset = center.addObserver(
            forName: AVAudioSession.mediaServicesWereResetNotification,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.isActive else { return }
                self.player = nil
                self.ensurePlaying()
            }
        }

        observers = [interruption, routeChange, mediaReset]
    }

    /// One second of 8 kHz, 16-bit, mono silent PCM wrapped in a minimal WAV header.
    private static let silentWavData: Data = {
        let sampleRate: UInt32 = 8_000
        let channels: UInt16 = 1
        let bitsPerSample: UInt16 = 16
        let byteRate: UInt32 = sampleRate * UInt32(channels) * UInt32(bitsPerSample / 8)
        let blockAlign: UInt16 = channels * (bitsPerSample / 8)
        let dataSize: UInt32 = byteRate
        let riffSize: UInt32 = 36 + dataSize

        var data = Data(capacity: Int(44 + dataSize))
        func appendLE<T: FixedWidthInteger>(_ value: T) {
            var le = value.littleEndian
            withUnsafeBytes(of: &le) { data.append(contentsOf: $0) }
        }
        data.append(contentsOf: "RIFF".utf8)
        appendLE(riffSize)
        data.append(contentsOf: "WAVE".utf8)
        data.append(contentsOf: "fmt ".utf8)
        appendLE(UInt32(16))
        appendLE(UInt16(1))
        appendLE(channels)
        appendLE(sampleRate)
        appendLE(byteRate)
        appendLE(blockAlign)
        appendLE(bitsPerSample)
        data.append(contentsOf: "data".utf8)
        appendLE(dataSize)
        data.append(Data(count: Int(dataSize)))
        return data
    }()
}
