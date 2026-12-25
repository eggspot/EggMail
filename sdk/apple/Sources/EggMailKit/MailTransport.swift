import EggMailCore
import Foundation

actor MailTransport {
    private let server: MailServer
    private let provideToken: TokenProvider
    private let session: URLSession
    private var token: String?
    private var asking: Task<String, any Error>?

    init(server: MailServer, provideToken: @escaping TokenProvider, configuration: URLSessionConfiguration? = nil) {
        self.server = server
        self.provideToken = provideToken
        let configuration = configuration ?? Self.ownConfiguration
        session = URLSession(configuration: configuration)
    }

    private static var ownConfiguration: URLSessionConfiguration {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.urlCache = nil
        configuration.waitsForConnectivity = false
        configuration.timeoutIntervalForRequest = 60
        return configuration
    }

    func answer(to request: Request) async -> Answer {
        guard var sent = urlRequest(for: request.path) else {
            return Answer(status: 400, body: "", retryAfterSeconds: nil)
        }
        sent.httpMethod = request.method
        for header in request.headers {
            sent.setValue(header.value, forHTTPHeaderField: header.name)
        }
        sent.httpBody = request.body.map { Data($0.utf8) }
        let file = request.file.map { URL(filePath: $0) }
        do {
            let (data, response) = try await exchange(sent, file: file)
            let retryAfter = response.value(forHTTPHeaderField: "Retry-After").flatMap(UInt32.init)
            let body = String(decoding: data, as: UTF8.self)
            return Answer(status: UInt16(clamping: response.statusCode), body: body, retryAfterSeconds: retryAfter)
        } catch is TokenProblem {
            return Answer(status: 401, body: "", retryAfterSeconds: nil)
        } catch {
            return Answer(status: 0, body: "", retryAfterSeconds: nil)
        }
    }

    func download(_ path: String) async throws -> Data {
        guard let request = urlRequest(for: path) else { throw URLError(.badURL) }
        let (data, response) = try await exchange(request, file: nil)
        guard response.statusCode == 200 else { throw URLError(.badServerResponse) }
        return data
    }

    func lines(of path: String) async throws -> AsyncLineSequence<URLSession.AsyncBytes> {
        guard var request = urlRequest(for: path) else { throw URLError(.badURL) }
        request.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        request.timeoutInterval = 90
        for isRefused in [false, true] {
            request.setValue("Bearer \(try await currentToken(isRefused: isRefused))", forHTTPHeaderField: "Authorization")
            let (bytes, response) = try await session.bytes(for: request)
            let status = (response as? HTTPURLResponse)?.statusCode
            if status == 200 { return bytes.lines }
            bytes.task.cancel()
            if status != 401 { throw URLError(.badServerResponse) }
        }
        throw TokenProblem()
    }

    func close() {
        session.invalidateAndCancel()
        token = nil
    }

    private func urlRequest(for path: String) -> URLRequest? {
        guard let url = server.url(of: path), url.host() == server.address.host() else { return nil }
        return URLRequest(url: url)
    }

    private func exchange(_ request: URLRequest, file: URL?) async throws -> (Data, HTTPURLResponse) {
        var request = request
        request.setValue("Bearer \(try await currentToken(isRefused: false))", forHTTPHeaderField: "Authorization")
        let first = try await send(request, file: file)
        guard first.1.statusCode == 401 else { return first }
        request.setValue("Bearer \(try await currentToken(isRefused: true))", forHTTPHeaderField: "Authorization")
        return try await send(request, file: file)
    }

    private func send(_ request: URLRequest, file: URL?) async throws -> (Data, HTTPURLResponse) {
        let (data, response) =
            if let file { try await session.upload(for: request, fromFile: file) } else { try await session.data(for: request) }
        guard let response = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
        return (data, response)
    }

    private func currentToken(isRefused: Bool) async throws -> String {
        if let token, !isRefused { return token }
        if let asking { return try await asking.value }
        let provideToken = provideToken
        let asking = Task { try await provideToken(isRefused) }
        self.asking = asking
        defer { self.asking = nil }
        do {
            let given = try await asking.value
            token = given
            return given
        } catch {
            token = nil
            throw TokenProblem()
        }
    }
}

struct TokenProblem: Error {}
