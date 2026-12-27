// The speech engine of macOS 26 and newer. Apple offers it to Swift alone, so this one file of the app
// is not Rust. It only does what `ears.rs` beside it asks for, and tells what happens.
//
// Every piece of work has a number of the caller. A number that is unknown or over does nothing, so
// each of these functions may be called twice, late, and from any thread.
import AVFoundation
import Speech

/// The number, what it is, and a text that lives as long as the call. It comes on any thread, and
/// can still come after `ears_cancel`.
public typealias Tell = @convention(c) (UInt, Int32, UnsafePointer<CChar>) -> Void

/// The same numbers stand in `eva_app::ears`.
private enum Said: Int32 {
    case live, stays, over, failed, ready, missing, progress, languages
}

private struct Work {
    let sound: AsyncStream<[Int16]>.Continuation?
    let task: Task<Void, Never>
}

/// macOS does not have this language on this Mac.
private struct Missing: Error {}

private let lock = NSLock()
nonisolated(unsafe) private var works: [UInt: Work] = [:]
/// The newest work of each name.
nonisolated(unsafe) private var named: [String: Task<Void, Never>] = [:]

/// Work with a `name` waits until the one before it with the same name is over.
private func begin(_ id: UInt, _ tell: @escaping Tell, sound: AsyncStream<[Int16]>.Continuation? = nil, name: String? = nil,
                   _ work: @escaping @Sendable (@escaping @Sendable (Said, String) -> Void) async throws -> Void) {
    let say: @Sendable (Said, String) -> Void = { said, text in text.withCString { tell(id, said.rawValue, $0) } }
    lock.withLock {
        let before = name.flatMap { named[$0] }
        let task = Task(priority: .userInitiated) {
            await before?.value
            do {
                try await work(say)
                say(.over, "")
            } catch is Missing {
                say(.missing, "")
            } catch {
                // Without the words of macOS, which may name a file of the person.
                let error = error as NSError
                say(.failed, "\(error.domain) \(error.code)")
            }
            _ = lock.withLock { works.removeValue(forKey: id) }
        }
        works[id] = Work(sound: sound, task: task)
        if let name { named[name] = task }
    }
}

/// Listen. `dictation` is the older of the two listeners. It knows more languages and takes `names`,
/// one in each line, to spell them right.
@_cdecl("ears_open")
public func earsOpen(_ id: UInt, _ dictation: Bool, _ language: UnsafePointer<CChar>, _ names: UnsafePointer<CChar>, _ tell: @escaping Tell) {
    guard #available(macOS 26, *) else { return }
    let listener = Listener(dictation, Locale(identifier: String(cString: language)))
    let names = String(cString: names).split(separator: "\n").map(String.init)
    let (sound, put) = AsyncStream<[Int16]>.makeStream()
    begin(id, tell, sound: put) { say in
        guard await listener.isHere() else { throw Missing() }
        try await listener.keep()
        let analyzer = SpeechAnalyzer(modules: [listener.module], options: .init(priority: .userInitiated, modelRetention: .lingering))
        let context = AnalysisContext()
        context.contextualStrings[.general] = names
        try await analyzer.setContext(context)
        try Task.checkCancellation()
        say(.ready, "")
        async let words: Void = listener.words { text, stays in say(stays ? .stays : .live, text) }
        do {
            guard let last = try await analyzer.analyzeSequence(sound.compactMap(input)) else {
                // Without sound macOS would never end the words. Leaving here does.
                return await analyzer.cancelAndFinishNow()
            }
            try await analyzer.finalizeAndFinish(through: last)
        } catch {
            await analyzer.cancelAndFinishNow()
            throw error
        }
        try await words
    }
}

/// Sound for a take: 16 bit, one channel, 16,000 times a second.
@_cdecl("ears_hear")
public func earsHear(_ id: UInt, _ samples: UnsafePointer<Int16>, _ count: Int) {
    let piece = Array(UnsafeBufferPointer(start: samples, count: count))
    _ = lock.withLock { works[id]?.sound?.yield(piece) }
}

/// No more sound comes. The words that are left still do.
@_cdecl("ears_end")
public func earsEnd(_ id: UInt) {
    lock.withLock { works[id]?.sound?.finish() }
}

/// Stop a take or the download of a language.
@_cdecl("ears_cancel")
public func earsCancel(_ id: UInt) {
    let work = lock.withLock { works.removeValue(forKey: id) }
    work?.sound?.finish()
    work?.task.cancel()
}

/// Four lines of languages: what the newer listener can write and what it has on this Mac, then the
/// same of dictation.
@_cdecl("ears_languages")
public func earsLanguages(_ id: UInt, _ tell: @escaping Tell) {
    guard #available(macOS 26, *) else { return }
    begin(id, tell) { say in
        let newer = SpeechTranscriber.isAvailable
        let all = await [
            newer ? SpeechTranscriber.supportedLocales : [], newer ? here(false) : [],
            DictationTranscriber.supportedLocales, here(true),
        ]
        say(.languages, all.map { $0.map { $0.identifier(.bcp47) }.joined(separator: " ") }.joined(separator: "\n"))
    }
}

/// Let macOS download a language. `.progress` tells how much of it is there, from 0 to 1.
@_cdecl("ears_fetch")
public func earsFetch(_ id: UInt, _ dictation: Bool, _ language: UnsafePointer<CChar>, _ tell: @escaping Tell) {
    guard #available(macOS 26, *) else { return }
    let language = String(cString: language), listener = Listener(dictation, Locale(identifier: language))
    // One that was stopped gives its language back, and only then the next one may keep it.
    begin(id, tell, name: language) { say in
        try await listener.keep()
        do {
            if let request = try await AssetInventory.assetInstallationRequest(supporting: [listener.module]) {
                let watch = request.progress.observe(\.fractionCompleted) { now, _ in say(.progress, "\(now.fractionCompleted)") }
                defer { watch.invalidate() }
                // Whoever stopped it before this moment gets no download any more.
                try Task.checkCancellation()
                let (ends, end) = AsyncThrowingStream<Void, Error>.makeStream()
                let download = Task {
                    do {
                        try await request.downloadAndInstall()
                        end.finish()
                    } catch {
                        end.finish(throwing: error)
                    }
                }
                // This is over at once after a stop, however long macOS takes for it.
                for try await _ in ends {}
                if Task.isCancelled {
                    request.progress.cancel()
                    download.cancel()
                    throw CancellationError()
                }
            }
            guard await listener.isHere() else { throw Missing() }
        } catch {
            // Else macOS would try again by itself later.
            await listener.letGo()
            throw error
        }
    }
}

/// The languages on this Mac, as `isHere` sees them.
@available(macOS 26, *)
private func here(_ dictation: Bool) async -> [Locale] {
    var here = await dictation ? DictationTranscriber.installedLocales : SpeechTranscriber.installedLocales
    for kept in await AssetInventory.reservedLocales where await Listener(dictation, kept).isHere() { here.append(kept) }
    return here
}

@available(macOS 26, *)
private enum Listener: Sendable {
    case newer(SpeechTranscriber, Locale)
    case dictation(DictationTranscriber, Locale)

    init(_ dictation: Bool, _ locale: Locale) {
        self = dictation
            ? .dictation(DictationTranscriber(locale: locale, contentHints: [], transcriptionOptions: [.punctuation], reportingOptions: [.volatileResults], attributeOptions: []), locale)
            : .newer(SpeechTranscriber(locale: locale, transcriptionOptions: [], reportingOptions: [.volatileResults, .fastResults], attributeOptions: []), locale)
    }

    var module: any SpeechModule {
        switch self {
        case .newer(let one, _): one
        case .dictation(let one, _): one
        }
    }

    var locale: Locale {
        switch self {
        case .newer(_, let locale), .dictation(_, let locale): locale
        }
    }

    func words(_ hear: (String, Bool) -> Void) async throws {
        switch self {
        case .newer(let one, _): for try await said in one.results { hear(String(said.text.characters), said.isFinal) }
        case .dictation(let one, _): for try await said in one.results { hear(String(said.text.characters), said.isFinal) }
        }
    }

    func isHere() async -> Bool {
        let listed = switch self {
        case .newer: await SpeechTranscriber.installedLocales.contains(where: isMine)
        case .dictation: await DictationTranscriber.installedLocales.contains(where: isMine)
        }
        if listed { return true }
        // The list may be late after a download. This is not, but only knows the languages that the app keeps.
        return await AssetInventory.status(forModules: [module]) == .installed
    }

    private func isMine(_ other: Locale) -> Bool {
        other.identifier(.bcp47) == locale.identifier(.bcp47)
    }

    /// An app has to say which languages it uses before it may use them, and macOS counts them. When
    /// there are too many, one of the others goes. Another take may want the place at the same moment.
    func keep() async throws {
        for _ in 1...5 {
            if (try? await AssetInventory.reserve(locale: locale)) != nil { return }
            let kept = await AssetInventory.reservedLocales
            if kept.count >= AssetInventory.maximumReservedLocales, let other = kept.first(where: { !isMine($0) }) {
                await AssetInventory.release(reservedLocale: other)
            }
        }
        try await AssetInventory.reserve(locale: locale)
    }

    /// macOS takes back only a locale that comes from its own list.
    func letGo() async {
        for one in await AssetInventory.reservedLocales where isMine(one) {
            await AssetInventory.release(reservedLocale: one)
        }
    }
}

@available(macOS 26, *)
@Sendable private func input(_ samples: [Int16]) -> AnalyzerInput? {
    let count = AVAudioFrameCount(samples.count)
    guard count > 0, let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16_000, channels: 1, interleaved: true),
          let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: count), let place = buffer.int16ChannelData else { return nil }
    buffer.frameLength = count
    place[0].update(from: samples, count: samples.count)
    return AnalyzerInput(buffer: buffer)
}
