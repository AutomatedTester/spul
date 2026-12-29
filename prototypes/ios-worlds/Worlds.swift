// An app that asks one address, shop.test, who it is, in each way that an app
// can. Nothing of Spul is in it. The answer is the name of a world, or REAL.
import AVFoundation
import Network
import SwiftUI
import WebKit

let env = ProcessInfo.processInfo.environment
let host = env["CASE_HOST"] ?? "shop.test"
let http = "http://\(host):\(env["CASE_HTTP"] ?? "80")"
let https = "https://\(host):\(env["CASE_HTTPS"] ?? "443")"
let plainPort = UInt16(env["CASE_HTTP"] ?? "80")!
let tlsPort = UInt16(env["CASE_HTTPS"] ?? "443")!
let secure = env["CASE_HTTPS"] != nil

func url(_ base: String, _ name: String, _ path: String = "who") -> URL {
    URL(string: "\(base)/\(path)?case=\(name.addingPercentEncoding(withAllowedCharacters: .alphanumerics)!)")!
}

/// Notes one answer, as a line of JSON.
let notes = DispatchQueue(label: "notes")
func note(_ name: String, _ answer: String) {
    notes.sync {
        let line = try! JSONSerialization.data(withJSONObject: ["case": name, "answer": answer]) + Data("\n".utf8)
        let file = FileHandle(forWritingAtPath: env["CASE_FILE"]!)!
        file.seekToEndOfFile()
        file.write(line)
        try! file.close()
    }
}

struct Odd: Error, CustomStringConvertible { let description: String }

/// The world whose picture is this wide, or whose sound is this long.
func world(_ n: Double) -> String { ["A", "B", "REAL"].indices.contains(Int(n.rounded()) - 1) ? ["A", "B", "REAL"][Int(n.rounded()) - 1] : "odd: \(n)" }

func said(_ d: Data) -> String { String(decoding: d, as: UTF8.self) }

func ask(_ session: URLSession, _ u: URL) async throws -> String { said(try await session.data(from: u).0) }

final class Download: NSObject, URLSessionDownloadDelegate, @unchecked Sendable {
    var done: CheckedContinuation<String, Error>?
    func urlSession(_: URLSession, downloadTask _: URLSessionDownloadTask, didFinishDownloadingTo at: URL) {
        done?.resume(returning: said((try? Data(contentsOf: at)) ?? Data()))
        done = nil
    }
    func urlSession(_: URLSession, task _: URLSessionTask, didCompleteWithError e: Error?) {
        if let e { done?.resume(throwing: e); done = nil }
    }
}

func background(_ u: URL) async throws -> String {
    let its = Download()
    let how = URLSessionConfiguration.background(withIdentifier: "dev.spul.\(UUID())")
    how.isDiscretionary = false
    let session = URLSession(configuration: how, delegate: its, delegateQueue: nil)
    return try await withCheckedThrowingContinuation { its.done = $0; session.downloadTask(with: u).resume() }
}

func webSocket(_ base: String, _ name: String) async throws -> String {
    let u = URL(string: url(base, name, "socket").absoluteString.replacingOccurrences(of: "http", with: "ws", range: nil))!
    let task = URLSession.shared.webSocketTask(with: u)
    task.resume()
    guard case .string(let s) = try await task.receive() else { throw Odd(description: "not text") }
    return s
}

func request(_ name: String) -> Data { Data("GET /who?case=\(name) HTTP/1.1\r\nHost: \(host)\r\nConnection: close\r\n\r\n".utf8) }
func body(_ d: Data) -> String { said(d).components(separatedBy: "\r\n\r\n").dropFirst().joined() }

func connection(_ how: NWParameters, _ port: UInt16, _ send: Data) async throws -> Data {
    let c = NWConnection(host: .init(host), port: .init(rawValue: port)!, using: how)
    defer { c.cancel() }
    return try await withCheckedThrowingContinuation { done in
        nonisolated(unsafe) var all = Data(), over = false
        func end(_ r: Result<Data, Error>) { if !over { over = true; done.resume(with: r) } }
        func more() {
            c.receive(minimumIncompleteLength: 1, maximumLength: 65536) { d, _, last, e in
                all += d ?? Data()
                if let e, all.isEmpty { end(.failure(e)) } else if last || e != nil { end(.success(all)) } else { more() }
            }
        }
        c.stateUpdateHandler = { s in
            switch s {
            case .ready: c.send(content: send, completion: .contentProcessed { _ in }); more()
            case .failed(let e), .waiting(let e): end(.failure(e))
            default: break
            }
        }
        c.start(queue: DispatchQueue(label: "connection"))
    }
}

/// Plain BSD sockets, as a networking library of its own would use them.
func raw(_ name: String) throws -> String {
    var want = addrinfo(), found: UnsafeMutablePointer<addrinfo>?
    want.ai_family = AF_INET
    want.ai_socktype = SOCK_STREAM
    let no = getaddrinfo(host, String(plainPort), &want, &found)
    guard no == 0, let a = found?.pointee else { throw Odd(description: "getaddrinfo: \(String(cString: gai_strerror(no)))") }
    return try rawTo(a.ai_addr, a.ai_addrlen, name)
}

func rawTo(_ to: UnsafePointer<sockaddr>, _ size: socklen_t, _ name: String) throws -> String {
    let s = socket(AF_INET, SOCK_STREAM, 0)
    defer { close(s) }
    guard connect(s, to, size) == 0 else { throw Odd(description: "connect: \(String(cString: strerror(errno)))") }
    let r = request(name)
    _ = r.withUnsafeBytes { write(s, $0.baseAddress, r.count) }
    var all = Data(), piece = [UInt8](repeating: 0, count: 4096)
    while case let n = read(s, &piece, piece.count), n > 0 { all.append(contentsOf: piece[..<n]) }
    return body(all)
}

/// The same with an address in place of a name.
func rawAddress(_ name: String) throws -> String {
    var a = sockaddr_in()
    a.sin_family = sa_family_t(AF_INET)
    a.sin_port = plainPort.bigEndian
    a.sin_addr.s_addr = inet_addr("127.0.0.1")
    return try withUnsafePointer(to: &a) {
        try $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { try rawTo($0, socklen_t(MemoryLayout<sockaddr_in>.size), name) }
    }
}

func read(_ s: CFReadStream) throws -> Data {
    guard CFReadStreamOpen(s) else { throw Odd(description: "the stream did not open") }
    var all = Data(), piece = [UInt8](repeating: 0, count: 4096)
    while true {
        let n = CFReadStreamRead(s, &piece, piece.count)
        if n < 0 { throw Odd(description: "the stream failed: \(String(describing: CFReadStreamCopyError(s)))") }
        if n == 0 { return all }
        all.append(contentsOf: piece[..<n])
    }
}

@available(iOS, deprecated: 9) @available(macOS, deprecated: 10.11)
func cfHTTP(_ u: URL) throws -> String {
    let m = CFHTTPMessageCreateRequest(nil, "GET" as CFString, u as CFURL, kCFHTTPVersion1_1).takeRetainedValue()
    return said(try read(CFReadStreamCreateForHTTPRequest(nil, m).takeRetainedValue()))
}

func socketStream(_ name: String) throws -> String {
    var r: Unmanaged<CFReadStream>?, w: Unmanaged<CFWriteStream>?
    CFStreamCreatePairWithSocketToHost(nil, host as CFString, UInt32(plainPort), &r, &w)
    let (reader, writer) = (r!.takeRetainedValue(), w!.takeRetainedValue())
    guard CFWriteStreamOpen(writer) else { throw Odd(description: "the stream did not open") }
    let d = [UInt8](request(name))
    guard CFWriteStreamWrite(writer, d, d.count) == d.count else { throw Odd(description: "write: \(String(describing: CFWriteStreamCopyError(writer)))") }
    return body(try read(reader))
}

func sound(_ base: String, _ name: String) async throws -> String {
    world(try await AVURLAsset(url: url(base, name, "sound.wav")).load(.duration).seconds)
}

/// Work that blocks its thread, on a thread of its own.
func off(_ work: @escaping () throws -> String) async throws -> String {
    nonisolated(unsafe) let work = work
    return try await withCheckedThrowingContinuation { c in Thread.detachNewThread { c.resume(with: Result { try work() }) } }
}

typealias Case = (String, () async throws -> String)
let own: URLSession = URLSession(configuration: .default)

func cases(_ base: String, _ s: String) -> [Case] {
    [
        ("shared session\(s)", { try await ask(.shared, url(base, "shared session\(s)")) }),
        ("own session\(s)", { try await ask(own, url(base, "own session\(s)")) }),
        ("ephemeral session\(s)", { try await ask(URLSession(configuration: .ephemeral), url(base, "ephemeral session\(s)")) }),
        ("background download\(s)", { try await background(url(base, "background download\(s)")) }),
        ("web socket\(s)", { try await webSocket(base, "web socket\(s)") }),
        ("Data of a URL\(s)", { try await off { said(try Data(contentsOf: url(base, "Data of a URL\(s)"))) } }),
        ("CFHTTP\(s)", { try await off { try cfHTTP(url(base, "CFHTTP\(s)")) } }),
        ("sound\(s)", { try await sound(base, "sound\(s)") }),
    ]
}

func apart() -> NWParameters {
    let p = NWParameters.tcp
    p.setPrivacyContext(NWParameters.PrivacyContext(description: "its own"))
    return p
}

let sockets: [Case] = [
    ("connection", { body(try await connection(.tcp, plainPort, request("connection"))) }),
    ("connection with its own context", { body(try await connection(apart(), plainPort, request("own-context"))) }),
    ("datagram", { said(try await datagram()) }),
    ("socket stream", { try await off { try socketStream("socket-stream") } }),
    ("raw socket", { try await off { try raw("raw-socket") } }),
    ("raw socket to an address", { try await off { try rawAddress("raw-address") } }),
]
let tls: [Case] = [("connection, TLS", { body(try await connection(.tls, tlsPort, request("connection-TLS"))) })]
let all: [Case] = cases(http, "") + sockets + (secure ? cases(https, ", TLS") + tls : [])

func datagram() async throws -> Data {
    let c = NWConnection(host: .init(host), port: .init(rawValue: plainPort)!, using: .udp)
    defer { c.cancel() }
    return try await withCheckedThrowingContinuation { done in
        nonisolated(unsafe) var over = false
        func end(_ r: Result<Data, Error>) { if !over { over = true; done.resume(with: r) } }
        c.stateUpdateHandler = { s in
            switch s {
            case .ready:
                c.send(content: Data("datagram".utf8), completion: .contentProcessed { _ in })
                c.receiveMessage { d, _, _, e in end(e.map { .failure($0) } ?? .success(d ?? Data())) }
            case .failed(let e), .waiting(let e): end(.failure(e))
            default: break
            }
        }
        c.start(queue: DispatchQueue(label: "datagram"))
    }
}

/// A case that never answers has no answer once CASE_WAIT seconds are up.
func go(_ c: Case) async {
    let first = NSLock()
    nonisolated(unsafe) var over = false
    func end(_ s: String) { first.withLock { if !over { over = true; note(c.0, s) } } }
    await withCheckedContinuation { (next: CheckedContinuation<Void, Never>) in
        nonisolated(unsafe) var gone = false
        func on() { first.withLock { if !gone { gone = true; next.resume() } } }
        nonisolated(unsafe) let work = c.1
        Task.detached { do { end(try await work()) } catch { end("error: \(error)") }; on() }
        DispatchQueue.global().asyncAfter(deadline: .now() + (Double(env["CASE_WAIT"] ?? "") ?? 15)) { end("no answer"); on() }
    }
}

// Web views. Each says what its page found out.

final class Page: NSObject, WKScriptMessageHandler, WKNavigationDelegate {
    let name: String
    init(_ name: String) { self.name = name }
    func userContentController(_: WKUserContentController, didReceive m: WKScriptMessage) {
        for (k, v) in m.body as? [String: Any] ?? [:] {
            note("\(name): \(k)", (v as? NSNumber).map { world($0.doubleValue) } ?? "\(v)")
        }
    }
    func webView(_: WKWebView, didFailProvisionalNavigation _: WKNavigation!, withError e: Error) { note("\(name): page", "error: \(e.localizedDescription)") }
}

@MainActor var pages: [Page] = []
@MainActor func webView(_ name: String, _ base: String, _ store: WKWebsiteDataStore) -> WKWebView {
    let page = Page(name), how = WKWebViewConfiguration()
    pages.append(page)
    how.websiteDataStore = store
    how.userContentController.add(page, name: "found")
    let v = WKWebView(frame: .init(x: 0, y: 0, width: 200, height: 60), configuration: how)
    v.navigationDelegate = page
    v.load(URLRequest(url: url(base, name, "page")))
    return v
}

#if os(macOS)
struct Web: NSViewRepresentable {
    let make: () -> WKWebView
    func makeNSView(context: Context) -> WKWebView { make() }
    func updateNSView(_: WKWebView, context: Context) {}
}
#else
struct Web: UIViewRepresentable {
    let make: () -> WKWebView
    func makeUIView(context: Context) -> WKWebView { make() }
    func updateUIView(_: WKWebView, context: Context) {}
}
#endif

struct Picture: View {
    let name: String, base: String
    var body: some View {
        AsyncImage(url: url(base, name, "picture.png")) { phase in
            switch phase {
            case .success(let i): i.background(GeometryReader { g in Color.clear.onAppear { note(name, world(g.size.width)) } })
            case .failure(let e): Text("no picture").onAppear { note(name, "error: \(e)") }
            default: Text("…")
            }
        }
    }
}

@main struct Worlds: App {
    var body: some Scene {
        WindowGroup {
            VStack {
                Text("Worlds")
                Picture(name: "AsyncImage", base: http)
                Web { webView("web view", http, .default()) }
                if secure {
                    Picture(name: "AsyncImage, TLS", base: https)
                    Web { webView("web view, TLS", https, .default()) }
                    Web { webView("web view that keeps nothing, TLS", https, .nonPersistent()) }
                } else {
                    Web { webView("web view that keeps nothing", http, .nonPersistent()) }
                }
            }
            .task {
                await withTaskGroup(of: Void.self) { g in for c in all { nonisolated(unsafe) let c = c; g.addTask { await go(c) } } }
                note("done", "")
            }
        }
    }
}
