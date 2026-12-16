import SwiftUI

struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var settings: Settings?
    @State private var saved: Settings?
    @State private var message: (text: String, failed: Bool)?
    @State private var cleanupProblem: String?

    var body: some View {
        Group {
            if settings != nil {
                tabs
            } else {
                ProgressView("Loading…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(width: 540, height: 460)
        .task(id: model.ready) { await load() }
        .task {
            // The cleanup model takes a while to download and load; follow along.
            while !Task.isCancelled {
                await checkCleanup()
                try? await Task.sleep(for: .seconds(2))
            }
        }
        .task(id: settings) {
            // Save shortly after the last change.
            guard let settings, settings != saved else { return }
            try? await Task.sleep(for: .milliseconds(500))
            if Task.isCancelled { return }
            await save(settings)
        }
    }

    /// A binding into the loaded settings. Only used once they are loaded.
    private func bind<T>(_ path: WritableKeyPath<Settings, T>) -> Binding<T> {
        Binding(
            get: { settings![keyPath: path] },
            set: { settings?[keyPath: path] = $0 })
    }

    private var tabs: some View {
        TabView {
            Form {
                Section {
                    LabeledContent("Hotkey") {
                        HotkeyRecorder(hotkey: bind(\.hotkey))
                    }
                    LabeledContent("Minimum hold") {
                        Stepper(
                            value: bind(\.minDuration), in: 0.05...5, step: 0.05
                        ) {
                            Text(
                                "\(settings!.minDuration, format: .number.precision(.fractionLength(2))) s"
                            )
                            .monospacedDigit()
                        }
                    }
                    Toggle("Play sounds", isOn: bind(\.sounds))
                } footer: {
                    Text(
                        "Click Record and press the key or keys you want to hold, like "
                            + "Right Option, Control + Option or Control + Space. "
                            + "Hold the hotkey to dictate, or double-tap it for hands-free. "
                            + "Presses shorter than the minimum hold are ignored."
                    )
                    .foregroundStyle(.secondary)
                }
                Section {
                    Toggle(
                        "Open at login",
                        isOn: Binding(
                            get: { LoginItem.shared.enabled },
                            set: { LoginItem.shared.set($0) }))
                    if let error = LoginItem.shared.error {
                        Text(error).foregroundStyle(.red)
                    }
                    if Updates.shared.available {
                        Toggle(
                            "Check for updates automatically",
                            isOn: Binding(
                                get: { Updates.shared.checksAutomatically },
                                set: { Updates.shared.checksAutomatically = $0 }))
                        LabeledContent("Updates") {
                            Button("Check Now…") { Updates.shared.check() }
                                .disabled(!Updates.shared.canCheck)
                        }
                    }
                }
                status
            }
            .formStyle(.grouped)
            .tabItem { Label("General", systemImage: "gearshape") }

            Form {
                Section {
                    Picker("Whisper model", selection: bind(\.model)) {
                        ForEach(models, id: \.0) { model in
                            Text(model.1).tag(model.0)
                        }
                    }
                    TextField("Language", text: bind(\.language), prompt: Text("Auto-detect"))
                } footer: {
                    Text(
                        "Changing the model reloads it, and downloads it the first time. "
                            + "Language is a code like en; leave it empty to auto-detect."
                    )
                    .foregroundStyle(.secondary)
                }
                status
            }
            .formStyle(.grouped)
            .tabItem { Label("Transcription", systemImage: "waveform") }

            Form {
                Section {
                    Toggle("Clean up transcripts", isOn: bind(\.cleanupEnabled))
                    Picker("Style", selection: bind(\.cleanupStyle)) {
                        Text("Standard: your wording, tidied").tag("standard")
                        Text("Professional: as you would write at work").tag("professional")
                        Text("Casual: as you would type in a chat").tag("casual")
                    }
                    .disabled(!settings!.cleanupEnabled)
                    Picker("Run the model with", selection: bind(\.cleanupBackend)) {
                        Text("Built in").tag("builtin")
                        Text("Ollama").tag("ollama")
                    }
                    .disabled(!settings!.cleanupEnabled)
                    if settings!.cleanupBackend == "ollama" {
                        TextField("Ollama model", text: bind(\.cleanupModel))
                            .disabled(!settings!.cleanupEnabled)
                        TextField("Ollama URL", text: bind(\.ollamaUrl))
                            .disabled(!settings!.cleanupEnabled)
                    } else {
                        Picker("Model", selection: bind(\.cleanupBuiltinModel)) {
                            ForEach(cleanupModels, id: \.0) { model in
                                Text(model.1).tag(model.0)
                            }
                        }
                        .disabled(!settings!.cleanupEnabled)
                    }
                } footer: {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(
                            "Removes filler words and applies \"no wait, I meant…\" "
                                + "corrections, using a small AI model on this Mac. Built in "
                                + "needs nothing else installed, and downloads the model the "
                                + "first time."
                        )
                        .foregroundStyle(.secondary)
                        if settings!.cleanupEnabled, let cleanupProblem {
                            Label(cleanupProblem, systemImage: "exclamationmark.triangle.fill")
                                .foregroundStyle(.orange)
                        }
                    }
                }
                status
            }
            .formStyle(.grouped)
            .tabItem { Label("Cleanup", systemImage: "sparkles") }

            Form {
                Section {
                    TextField("Paste key", text: bind(\.pasteKey))
                    Toggle("Add a trailing space", isOn: bind(\.appendSpace))
                    Toggle("Restore the clipboard after pasting", isOn: bind(\.restoreClipboard))
                } footer: {
                    Text("The paste key is sent after the text is copied. Normally cmd+v.")
                        .foregroundStyle(.secondary)
                }
                status
            }
            .formStyle(.grouped)
            .tabItem { Label("Output", systemImage: "doc.on.clipboard") }

            Form {
                Section {
                    PermissionRows()
                }
                if let info = model.info {
                    Section {
                        LabeledContent("Settings file") {
                            Button("Show in Finder") { reveal(info.configFile) }
                        }
                        if let log = info.logFile {
                            LabeledContent("Log") {
                                Button("Show in Finder") { reveal(log) }
                            }
                        }
                        LabeledContent("Version", value: info.version)
                    }
                }
            }
            .formStyle(.grouped)
            .tabItem { Label("Permissions", systemImage: "lock.shield") }
        }
    }

    @ViewBuilder
    private var status: some View {
        if let message, message.failed {
            Section {
                Label(message.text, systemImage: "exclamationmark.triangle.fill")
                    .foregroundStyle(.red)
            }
        }
    }

    /// The built-in cleanup models, plus the current one if it is a file of the user's own.
    private var cleanupModels: [(String, String)] {
        var list = [
            ("granite4-micro", "Granite 4.0 micro (IBM, 2.1 GB)"),
            ("gemma3-4b", "Gemma 3 4B (Google, 2.5 GB)"),
            ("ministral3-3b", "Ministral 3 3B (Mistral, 2.1 GB)"),
            ("llama3.2-3b", "Llama 3.2 3B (Meta, 2.0 GB)"),
            ("qwen2.5-1.5b", "Qwen 2.5 1.5B (Alibaba, 1.0 GB, smallest)"),
        ]
        if let current = settings?.cleanupBuiltinModel, !list.contains(where: { $0.0 == current }) {
            list.append((current, current))
        }
        return list
    }

    private var models: [(String, String)] {
        var list = [
            ("large-v3-turbo", "large-v3-turbo (default)"),
            ("large-v3", "large-v3 (most accurate, slower)"),
            ("medium", "medium"),
            ("small", "small"),
            ("base", "base"),
        ]
        if let current = settings?.model, !list.contains(where: { $0.0 == current }) {
            list.append((current, current))
        }
        return list
    }

    private func reveal(_ path: String) {
        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
    }

    private func load() async {
        guard model.ready, settings == nil else { return }
        if let s: Settings = try? await Core.call("settings") {
            saved = s
            settings = s
        }
        await checkCleanup()
    }

    private func save(_ new: Settings) async {
        do {
            let encoder = JSONEncoder()
            encoder.keyEncodingStrategy = .convertToSnakeCase
            let object = try JSONSerialization.jsonObject(with: encoder.encode(new))
            let applied: Settings = try await Core.call("set_settings", ["settings": object])
            saved = applied
            message = nil
            await checkCleanup()
        } catch {
            message = ("Not saved: \(error.localizedDescription)", true)
        }
    }

    private func checkCleanup() async {
        guard model.ready else { return }
        let status: CoreStatus? = try? await Core.call("status")
        cleanupProblem = status?.cleanupProblem
    }
}
