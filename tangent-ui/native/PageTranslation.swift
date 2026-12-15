// Copyright 2026 The Tangent Authors
// Apple Translation adapter. Secant owns the controls and the document reply.
import AppKit
import NaturalLanguage
import SwiftUI
import Translation

private struct Pair: Codable {
    let source, target: String
    var from: Locale.Language { Locale.Language(identifier: source) }
    var to: Locale.Language { Locale.Language(identifier: target) }
}

private struct Input: Decodable {
    let strings: [String]
    let pair: Pair?
    let translate, download: Bool

    var initialPair: Pair {
        if let pair { return pair }
        let sample = String(strings.prefix(100).joined(separator: " ").prefix(5000))
        let language = NLLanguageRecognizer.dominantLanguage(for: sample)?.rawValue ?? "und"
        let preferred = Locale.preferredLanguages.first ?? Locale.current.identifier
        return Pair(source: Locale.Language(identifier: language).minimalIdentifier,
                    target: Locale.Language(identifier: preferred).minimalIdentifier)
    }
}

private struct Language: Encodable {
    let id, name: String
}

private struct Event: Encodable {
    let status: String
    var pair: Pair?
    var languages: [Language]?
    var completed: Int?
    var values: [String]?
}

private typealias Callback = @convention(c) (UInt64, UInt64, UnsafePointer<CChar>?) -> Void

@available(macOS 15, *)
@MainActor
private final class Job {
    static var jobs: [UInt64: Job] = [:]
    let window, token: UInt64
    let callback: Callback
    var task: Task<Void, Never>?
    var host: NSView?

    init(_ window: UInt64, _ token: UInt64, _ callback: @escaping Callback) {
        self.window = window
        self.token = token
        self.callback = callback
    }

    func stop() {
        Self.jobs[window] = nil
        task?.cancel()
        host?.removeFromSuperview()
        host = nil
    }

    func send(_ event: Event) {
        guard Self.jobs[window] === self else { return }
        if event.completed == nil { stop() }
        guard let data = try? JSONEncoder().encode(event) else {
            callback(window, token, nil)
            return
        }
        String(decoding: data, as: UTF8.self).withCString { callback(window, token, $0) }
    }

    nonisolated static func supported() async -> [Language] {
        let ids = await LanguageAvailability().supportedLanguages.map(\.minimalIdentifier)
        return Set(ids).map {
            Language(id: $0, name: Locale.current.localizedString(forIdentifier: $0) ?? $0)
        }.sorted { $0.name.localizedCompare($1.name) == .orderedAscending }
    }

    func start(_ input: Input, in parent: NSWindow) {
        Self.jobs[window] = self
        let pair = input.initialPair
        if !input.translate {
            task = Task {
                let languages = await Self.supported()
                let status: String
                if pair.source == "und" {
                    status = "unknown"
                } else if pair.from.languageCode == pair.to.languageCode {
                    status = "same"
                } else {
                    switch await LanguageAvailability().status(from: pair.from, to: pair.to) {
                    case .installed: status = "ready"
                    case .supported: status = "download"
                    default: status = "unsupported"
                    }
                }
                send(Event(status: status, pair: pair, languages: languages))
            }
            return
        }
        if #available(macOS 26, *), !input.download {
            task = Task {
                await translate(TranslationSession(installedSource: pair.from, target: pair.to), input)
            }
            return
        }
        // Older systems and language-pack consent require a view-bound session.
        // This invisible task host has no controls and never takes focus.
        guard let view = parent.contentView else { send(Event(status: "failed")); return }
        let config = TranslationSession.Configuration(source: pair.from, target: pair.to)
        let runner = Color.clear.allowsHitTesting(false).accessibilityHidden(true)
            .translationTask(config) { @Sendable [weak self] session in
                await self?.translate(session, input)
            }
        let host = NSHostingView(rootView: runner)
        host.frame = NSRect(x: 0, y: 0, width: 1, height: 1)
        self.host = host
        view.addSubview(host, positioned: .below, relativeTo: nil)
    }

    nonisolated func translate(_ session: TranslationSession, _ input: Input) async {
        do {
            if input.download { try await session.prepareTranslation() }
            var values: [String] = []
            for start in stride(from: 0, to: input.strings.count, by: 64) {
                try Task.checkCancellation()
                let end = min(start + 64, input.strings.count)
                let batch = input.strings[start..<end].map { TranslationSession.Request(sourceText: $0) }
                let responses = try await session.translations(from: batch)
                values.append(contentsOf: responses.map(\.targetText))
                await send(Event(status: "progress", completed: end))
            }
            try Task.checkCancellation()
            await send(Event(status: "result", values: values))
        } catch {
            await send(Event(status: "failed"))
        }
    }
}

// A superseding operation or a null request cancels the previous job.
// The Rust handle is generational and the token identifies one operation.
@MainActor
@_cdecl("tangent_translation_job")
public func translationJob(_ window: UInt64, _ token: UInt64, _ parent: UnsafeMutableRawPointer?,
                           _ json: UnsafePointer<CChar>?,
                           _ callback: @escaping @convention(c) (UInt64, UInt64, UnsafePointer<CChar>?) -> Void) {
    guard #available(macOS 15, *) else { if json != nil { callback(window, token, nil) }; return }
    Job.jobs[window]?.stop()
    guard let json else { return }
    guard let parent, let input = try? JSONDecoder().decode(Input.self, from: Data(String(cString: json).utf8)) else {
        callback(window, token, nil)
        return
    }
    Job(window, token, callback).start(input, in: Unmanaged<NSWindow>.fromOpaque(parent).takeUnretainedValue())
}
