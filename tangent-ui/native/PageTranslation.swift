// Copyright 2026 The Tangent Authors.
// The popover owns the TranslationSession. Page text stays on this Mac.
import AppKit
import NaturalLanguage
import SwiftUI
import Translation

private struct LanguagePair: Codable, Equatable {
    var source: String
    var target: String

    var from: Locale.Language { Locale.Language(identifier: source) }
    var to: Locale.Language { Locale.Language(identifier: target) }
}

private struct TranslationInput: Decodable {
    struct Anchor: Decodable {
        let x, y, w, h: Double
    }
    let strings: [String]
    let pair: LanguagePair?
    let anchor: Anchor?

    var initialPair: LanguagePair {
        if let pair { return pair }
        let sample = String(strings.prefix(100).joined(separator: " ").prefix(5000))
        let language = NLLanguageRecognizer.dominantLanguage(for: sample)?.rawValue ?? "und"
        let preferred = Locale.preferredLanguages.first ?? Locale.current.identifier
        return LanguagePair(source: Locale.Language(identifier: language).minimalIdentifier,
                            target: Locale.Language(identifier: preferred).minimalIdentifier)
    }
}

private struct TranslationReply: Encodable {
    var pair: LanguagePair?
    var values: [String]?
    var restore = false
}

@available(macOS 15, *)
private struct PageTranslation: View {
    let input: TranslationInput
    let finish: @MainActor (TranslationReply?) -> Void

    @State private var languages: [String] = []
    @State private var pair: LanguagePair
    @State private var availability: LanguageAvailability.Status?
    @State private var request: TranslationSession.Configuration?
    @State private var failure: String?
    @State private var completed = 0

    init(input: TranslationInput, finish: @escaping @MainActor (TranslationReply?) -> Void) {
        self.input = input
        self.finish = finish
        _pair = State(initialValue: input.initialPair)
    }

    nonisolated private static func supportedLanguages() async -> [String] {
        await LanguageAvailability().supportedLanguages.map(\.minimalIdentifier)
    }

    private func name(_ identifier: String) -> String {
        if identifier == "und" { return "Choose a language" }
        return Locale.current.localizedString(forIdentifier: identifier) ?? identifier
    }

    private func picker(_ title: String, _ selection: Binding<String>) -> some View {
        Picker(title, selection: selection) {
            if !languages.contains(selection.wrappedValue) {
                Text(name(selection.wrappedValue)).tag(selection.wrappedValue)
            }
            ForEach(languages, id: \.self) { language in
                Text(name(language)).tag(language)
            }
        }
        .labelsHidden()
        .accessibilityLabel(title)
        .frame(maxWidth: .infinity)
        .disabled(request != nil)
    }

    private var unchanged: Bool { pair == input.pair }
    private var sameLanguage: Bool { pair.from.languageCode == pair.to.languageCode }

    private var explanation: String {
        if let failure { return failure }
        if request != nil {
            return completed == 0 && availability == .supported
                ? "Preparing languages…" : "Translating on this Mac…"
        }
        if unchanged { return "Choose another language or show the original page." }
        if pair.source == "und" { return "Choose the language of the original page." }
        if sameLanguage { return "Choose a different language to translate into." }
        switch availability {
        case .installed: return "Page text stays on this Mac."
        case .supported: return "Apple needs to download language data for offline translation. Page text stays on this Mac."
        case .unsupported: return "Apple Translation doesn’t support this language pair."
        default: return "Checking available languages…"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Image(systemName: "translate").foregroundStyle(Color.accentColor)
                Text(unchanged ? "Page translated" : "Translate page").font(.headline)
                Spacer()
                Button { finish(nil) } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(request == nil ? "Close" : "Cancel translation")
                .keyboardShortcut(.cancelAction)
            }
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 8) {
                GridRow {
                    Text("From").foregroundStyle(.secondary)
                    picker("From", $pair.source)
                }
                GridRow {
                    Text("To").foregroundStyle(.secondary)
                    picker("To", $pair.target)
                }
            }
            Text(explanation)
                .font(.callout)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                if request != nil {
                    ProgressView(value: Double(completed), total: Double(input.strings.count))
                    Button("Cancel") { finish(nil) }
                } else {
                    if input.pair != nil {
                        Button("Show Original") { finish(TranslationReply(restore: true)) }
                    }
                    Spacer()
                    if unchanged {
                        Button("Done") { finish(nil) }.keyboardShortcut(.defaultAction)
                    } else {
                        Button(availability == .supported ? "Download and Translate" : "Translate") {
                            completed = 0
                            failure = nil
                            request = .init(source: pair.from, target: pair.to)
                        }
                        .keyboardShortcut(.defaultAction)
                        .disabled(sameLanguage || pair.source == "und" ||
                                  (availability != .installed && availability != .supported))
                    }
                }
            }
        }
        .padding(16)
        .frame(width: 334)
        .fixedSize(horizontal: false, vertical: true)
        .task(id: pair) {
            availability = nil
            failure = nil
            if languages.isEmpty {
                let supported = await Self.supportedLanguages()
                guard !Task.isCancelled else { return }
                languages = Set(supported).sorted { name($0).localizedCompare(name($1)) == .orderedAscending }
            }
            guard !unchanged, !sameLanguage, pair.source != "und" else { return }
            let result = await LanguageAvailability().status(from: pair.from, to: pair.to)
            guard !Task.isCancelled else { return }
            availability = result
        }
        .translationTask(request, action: translate)
    }

    nonisolated private func translate(_ session: TranslationSession) async {
        do {
            if await availability == .supported { try await session.prepareTranslation() }
            var translated: [String] = []
            let strings = input.strings
            for start in stride(from: 0, to: strings.count, by: 64) {
                try Task.checkCancellation()
                let end = min(start + 64, strings.count)
                let batch = strings[start..<end].map { TranslationSession.Request(sourceText: $0) }
                let responses = try await session.translations(from: batch)
                translated.append(contentsOf: responses.map(\.targetText))
                await MainActor.run { completed = end }
            }
            try Task.checkCancellation()
            await finish(TranslationReply(pair: pair, values: translated))
        } catch {
            guard !Task.isCancelled else { return }
            await MainActor.run {
                request = nil
                failure = "Translation didn’t finish. The page is unchanged. Try again."
            }
        }
    }
}

// Each window owns one transient popover. Outside clicks, Escape and window
// closure release the host's document receipt through the same completion.
@available(macOS 15, *)
@MainActor
private final class TranslationPopover: NSObject, NSPopoverDelegate {
    private static var open: [ObjectIdentifier: TranslationPopover] = [:]
    private let windowID: ObjectIdentifier
    private let popover = NSPopover()
    private let complete: (TranslationReply?) -> Void

    init(parent: NSWindow, complete: @escaping (TranslationReply?) -> Void) {
        self.windowID = ObjectIdentifier(parent)
        self.complete = complete
        super.init()
        NotificationCenter.default.addObserver(self, selector: #selector(parentClosed),
                                               name: NSWindow.willCloseNotification, object: parent)
    }

    func show(_ input: TranslationInput, in view: NSView) {
        guard Self.open[windowID] == nil else {
            complete(nil)
            return
        }
        Self.open[windowID] = self
        let host = NSHostingController(rootView: PageTranslation(input: input) { [weak self] reply in
            self?.finish(reply)
        })
        host.sizingOptions = [.preferredContentSize, .intrinsicContentSize]
        popover.contentViewController = host
        popover.behavior = .transient
        popover.delegate = self
        let anchor = input.anchor
        let x = anchor.map { $0.x + $0.w / 2 } ?? view.bounds.midX
        let y = anchor.map { $0.y + $0.h } ?? 36
        let point = NSRect(x: x, y: view.isFlipped ? y : view.bounds.height - y, width: 1, height: 1)
        popover.show(relativeTo: point, of: view, preferredEdge: .minY)
        if !popover.isShown { finish(nil) }
    }

    @objc private func parentClosed() { finish(nil) }
    func popoverDidClose(_ notification: Notification) { finish(nil) }

    private func finish(_ reply: TranslationReply?) {
        guard Self.open[windowID] === self else { return }
        Self.open[windowID] = nil
        popover.delegate = nil
        popover.close()
        complete(reply)
    }
}

@MainActor
@_cdecl("tangent_show_translation")
public func showTranslation(_ window: UnsafeMutableRawPointer, _ json: UnsafePointer<CChar>,
                            _ context: UnsafeMutableRawPointer,
                            _ done: @escaping @convention(c) (UnsafeMutableRawPointer, UnsafePointer<CChar>?) -> Void) {
    let parent = Unmanaged<NSWindow>.fromOpaque(window).takeUnretainedValue()
    guard #available(macOS 15, *), parent.attachedSheet == nil, let view = parent.contentView,
          let input = try? JSONDecoder().decode(TranslationInput.self, from: Data(String(cString: json).utf8)),
          !input.strings.isEmpty else {
        done(context, nil)
        return
    }
    TranslationPopover(parent: parent) { reply in
        if let reply, let data = try? JSONEncoder().encode(reply) {
            String(decoding: data, as: UTF8.self).withCString { done(context, $0) }
        } else {
            done(context, nil)
        }
    }.show(input, in: view)
}
