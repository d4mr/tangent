// Copyright 2026 The Tangent Authors.
// The sheet owns the TranslationSession. No page text is sent to a server.
import AppKit
import NaturalLanguage
import SwiftUI
import Translation

@available(macOS 15, *)
private struct LanguagePair: Equatable {
    var source: Locale.Language
    var target: Locale.Language
}

@available(macOS 15, *)
private struct PageTranslation: View {
    let strings: [String]
    let finish: @MainActor ([String]?) -> Void

    @State private var languages: [Locale.Language] = []
    @State private var pair: LanguagePair
    @State private var status: LanguageAvailability.Status?
    @State private var request: TranslationSession.Configuration?
    @State private var failure: String?

    init(strings: [String], finish: @escaping @MainActor ([String]?) -> Void) {
        self.strings = strings
        self.finish = finish
        let sample = String(strings.prefix(100).joined(separator: " ").prefix(5000))
        let source = NLLanguageRecognizer.dominantLanguage(for: sample)?.rawValue ?? "und"
        let target = Locale.preferredLanguages.first ?? Locale.current.identifier
        _pair = State(initialValue: LanguagePair(source: Locale.Language(identifier: source),
                                                 target: Locale.Language(identifier: target)))
    }

    nonisolated private static func supportedLanguages() async -> [Locale.Language] {
        await LanguageAvailability().supportedLanguages
    }

    private func name(_ language: Locale.Language) -> String {
        Locale.current.localizedString(forIdentifier: language.minimalIdentifier)
            ?? language.minimalIdentifier
    }

    private func picker(_ title: String, _ selection: Binding<Locale.Language>) -> some View {
        Picker(title, selection: selection) {
            if !languages.contains(selection.wrappedValue) {
                Text(name(selection.wrappedValue)).tag(selection.wrappedValue)
            }
            ForEach(languages, id: \.self) { language in
                Text(name(language)).tag(language)
            }
        }
        .disabled(request != nil)
    }

    private var explanation: String {
        if let failure { return failure }
        if request != nil { return "Translating on this Mac…" }
        if pair.source.languageCode == pair.target.languageCode {
            return "Choose a different language to translate into."
        }
        switch status {
        case .installed: return "These languages are installed. Translation works offline."
        case .supported:
            return "Apple needs to download language data. It uses disk space and lets you translate offline. You can cancel the download."
        case .unsupported: return "Apple Translation doesn’t support this language pair. Try another language."
        default: return "Checking available languages…"
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Translate Page").font(.title2.bold())
            Text("Apple identifies and translates text on this Mac. Page text stays on this device.")
            picker("From", $pair.source)
            picker("To", $pair.target)
            Text(explanation).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack {
                if request != nil { ProgressView().controlSize(.small) }
                Spacer()
                Button("Cancel") { finish(nil) }.keyboardShortcut(.cancelAction)
                Button(status == .supported ? "Download and Translate" : "Translate") {
                    failure = nil
                    request = .init(source: pair.source, target: pair.target)
                }
                .keyboardShortcut(.defaultAction)
                .disabled(request != nil || (status != .installed && status != .supported))
            }
        }
        .padding(24).frame(width: 420)
        .task(id: pair) {
            status = nil
            failure = nil
            if languages.isEmpty {
                let supported = await Self.supportedLanguages()
                guard !Task.isCancelled else { return }
                languages = supported.sorted { name($0).localizedCompare(name($1)) == .orderedAscending }
            }
            let result = await LanguageAvailability().status(from: pair.source, to: pair.target)
            guard !Task.isCancelled else { return }
            status = result
        }
        .translationTask(request, action: translate)
    }

    nonisolated private func translate(_ session: TranslationSession) async {
        do {
            if await status == .supported { try await session.prepareTranslation() }
            var translated: [String] = []
            for start in stride(from: 0, to: strings.count, by: 64) {
                try Task.checkCancellation()
                let end = min(start + 64, strings.count)
                let batch = strings[start..<end].map { TranslationSession.Request(sourceText: $0) }
                let responses = try await session.translations(from: batch)
                translated.append(contentsOf: responses.map(\.targetText))
            }
            try Task.checkCancellation()
            await finish(translated)
        } catch {
            guard !Task.isCancelled else { return }
            await MainActor.run {
                request = nil
                failure = "Translation didn’t finish. The page is unchanged. Try again or cancel."
            }
        }
    }
}

// The host holds the document receipt until the sheet finishes, including
// cancellation and parent-window closure. Exactly one completion owns it.
@MainActor
@_cdecl("tangent_show_translation")
public func showTranslation(_ window: UnsafeMutableRawPointer, _ json: UnsafePointer<CChar>,
                            _ context: UnsafeMutableRawPointer,
                            _ done: @escaping @convention(c) (UnsafeMutableRawPointer, UnsafePointer<CChar>?) -> Void) {
    let parent = Unmanaged<NSWindow>.fromOpaque(window).takeUnretainedValue()
    guard #available(macOS 15, *), parent.attachedSheet == nil,
          let strings = try? JSONDecoder().decode([String].self, from: Data(String(cString: json).utf8)),
          !strings.isEmpty else {
        done(context, nil)
        return
    }
    let sheet = NSWindow(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: false)
    sheet.isReleasedWhenClosed = false
    var output: String?
    let view = PageTranslation(strings: strings) { [weak sheet] result in
        guard let sheet, let owner = sheet.sheetParent else { return }
        if let result, let data = try? JSONEncoder().encode(result) {
            output = String(decoding: data, as: UTF8.self)
        }
        owner.endSheet(sheet)
    }
    let host = NSHostingController(rootView: view)
    host.sizingOptions = [.preferredContentSize, .intrinsicContentSize]
    sheet.contentViewController = host
    sheet.setContentSize(host.view.fittingSize)
    parent.beginSheet(sheet) { _ in
        if let output {
            output.withCString { done(context, $0) }
        } else {
            done(context, nil)
        }
    }
}
