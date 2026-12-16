import CHeyListen
import Foundation
import os

/// Talks to the Rust core (src/ffi.rs): JSON requests in, JSON replies out.
enum Core {
    struct Failure: LocalizedError {
        let message: String
        var errorDescription: String? { message }
    }

    private struct Reply<T: Decodable>: Decodable {
        let ok: T?
        let error: String?
    }

    private static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    private static let log = Logger(subsystem: "hey-listen", category: "core")

    static func start() {
        hl_start()
    }

    private static func send<T: Decodable>(_ body: Data) throws -> T {
        do {
            return try exchange(body)
        } catch {
            let request = String(data: body, encoding: .utf8) ?? "?"
            log.error("request \(request, privacy: .public) failed: \(String(describing: error), privacy: .public)")
            throw error
        }
    }

    private static func exchange<T: Decodable>(_ body: Data) throws -> T {
        guard let text = String(data: body, encoding: .utf8) else {
            throw Failure(message: "request is not UTF-8")
        }
        guard let raw = text.withCString({ hl_request($0) }) else {
            throw Failure(message: "no reply from the core")
        }
        defer { hl_free(raw) }
        let reply = try decoder.decode(Reply<T>.self, from: Data(bytes: raw, count: strlen(raw)))
        if let error = reply.error {
            throw Failure(message: error)
        }
        guard let value = reply.ok else {
            throw Failure(message: "empty reply from the core")
        }
        return value
    }

    private static func body(_ op: String, _ params: [String: Any]) throws -> Data {
        var request = params
        request["op"] = op
        return try JSONSerialization.data(withJSONObject: request)
    }

    /// For requests that only read memory (tick, permissions). Fine on the main thread.
    static func now<T: Decodable>(_ op: String, _ params: [String: Any] = [:]) throws -> T {
        try send(body(op, params))
    }

    /// For requests that read files or the network. Runs off the main thread.
    static func call<T: Decodable & Sendable>(
        _ op: String, _ params: [String: Any] = [:]
    ) async throws -> T {
        let data = try body(op, params)
        return try await Task.detached(priority: .userInitiated) {
            try send(data) as T
        }.value
    }
}

/// A reply with nothing in it worth reading.
struct Ignored: Decodable, Sendable {
    init(from decoder: Decoder) throws {}
}

// MARK: - Replies

struct Download: Decodable, Sendable, Equatable {
    let file: String
    let done: Int64
    let total: Int64?
}

struct Tick: Decodable, Sendable, Equatable {
    var phase: String
    var state: String
    var hotkey: String?
    var hotkeyLabel: String?
    var revision: Int?
    var download: Download?
    var error: String?
}

struct Permissions: Decodable, Sendable, Equatable {
    var inputMonitoring: Bool
    var accessibility: Bool
}

struct Info: Decodable, Sendable {
    let version: String
    let configFile: String
    let modelsDir: String
    let logFile: String?
}

struct Entry: Decodable, Sendable, Identifiable, Equatable {
    let id: Int
    let time: String
    let raw: String
    let text: String
    let duration: Double?
    let words: Int
}

struct HistoryPage: Decodable, Sendable {
    let total: Int
    let entries: [Entry]
}

struct DayCount: Decodable, Sendable, Identifiable, Equatable {
    let date: String
    let words: Int
    let dictations: Int
    var id: String { date }
}

struct Stats: Decodable, Sendable, Equatable {
    let totalWords: Int
    let totalDictations: Int
    let wordsToday: Int
    let words7D: Int
    let avgWpm: Double?
    let streakDays: Int
    let minutesSaved: Double
    let daily: [DayCount]
}

/// Progress of recording a new hotkey.
struct HotkeyCapture: Decodable, Sendable {
    let active: Bool
    let held: String
    let hotkey: String?
    let label: String?
    let error: String?
}

struct Vocabulary: Decodable, Sendable {
    let words: [String]
}

struct Unpasted: Decodable, Sendable {
    let text: String?
}

struct CoreStatus: Decodable, Sendable {
    /// Why dictations are not being cleaned up right now, when cleanup is on.
    let cleanupProblem: String?
}

struct Settings: Codable, Sendable, Equatable {
    var hotkey: String
    var minDuration: Double
    var language: String
    var model: String
    var cleanupEnabled: Bool
    /// "builtin" or "ollama".
    var cleanupBackend: String
    /// "standard", "professional" or "casual".
    var cleanupStyle: String
    var cleanupBuiltinModel: String
    /// The Ollama model.
    var cleanupModel: String
    var ollamaUrl: String
    var sounds: Bool
    var appendSpace: Bool
    var restoreClipboard: Bool
    var pasteKey: String
}
