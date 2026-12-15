import ReaderMobile
import SwiftUI
import UniformTypeIdentifiers

@main
struct ReaderApplication: App {
    var body: some Scene {
        WindowGroup { ReaderScreen() }
    }
}

private struct ReaderScreen: View {
    @StateObject private var files = FileDialogs()

    var body: some View {
        ReaderView(files: files)
            .ignoresSafeArea()
            .fileImporter(isPresented: $files.opening, allowedContentTypes: TextDocument.readableContentTypes) {
                files.didOpen($0)
            }
            .fileExporter(
                isPresented: $files.saving,
                document: files.document,
                contentType: files.contentType,
                defaultFilename: files.filename
            ) { result in
                files.document = nil
                switch result {
                case .success:
                    files.host?.finishExport(success: true)
                case .failure(let error):
                    files.host?.finishExport(success: false)
                    files.report(error)
                }
            }
    }
}

private struct ReaderView: UIViewControllerRepresentable {
    @Environment(\.scenePhase) private var phase
    let files: FileDialogs

    func makeCoordinator() -> ReaderHost { ReaderHost() }

    func makeUIViewController(context: Context) -> UIViewController {
        files.host = context.coordinator
        return context.coordinator.viewController(files: files)
    }

    func updateUIViewController(_ controller: UIViewController, context: Context) {
        context.coordinator.setForeground(active: phase == .active)
    }

    static func dismantleUIViewController(_ controller: UIViewController, coordinator: ReaderHost) {
        coordinator.dispose()
    }
}

private final class FileDialogs: NSObject, ReaderFiles, ObservableObject {
    weak var host: ReaderHost?
    @Published var opening = false
    @Published var saving = false
    var filename = ""
    var contentType = UTType.plainText
    var document: TextDocument?

    func openFile() {
        opening = true
    }

    func saveFile(name: String, text: String) {
        filename = name
        contentType = name.hasSuffix(".md") ? TextDocument.markdown : .plainText
        document = TextDocument(bytes: Data(text.utf8))
        saving = true
    }

    func didOpen(_ result: Result<URL, Error>) {
        Task { @MainActor in
            do {
                let url = try result.get()
                guard let host else { return }
                let id = host.beginImport()
                do {
                    let bytes = try await Task.detached { try Self.readFile(url) }.value
                    host.finishImport(id: id, name: url.lastPathComponent, data: bytes, error: nil)
                } catch {
                    host.finishImport(id: id, name: url.lastPathComponent, data: nil, error: error.localizedDescription)
                }
            } catch {
                report(error)
            }
        }
    }

    private static func readFile(_ url: URL) throws -> Data {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        let limit = 16 * 1024 * 1024 + 1
        var bytes = Data()
        while bytes.count < limit {
            guard let part = try file.read(upToCount: min(65536, limit - bytes.count)),
                  !part.isEmpty else { break }
            bytes.append(part)
        }
        return bytes
    }

    func report(_ error: Error) {
        if (error as? CocoaError)?.code != .userCancelled {
            host?.reportError(message: error.localizedDescription)
        }
    }
}

private struct TextDocument: FileDocument {
    static let markdown = UTType(filenameExtension: "md") ?? .plainText
    static let readableContentTypes: [UTType] = [.plainText, markdown]
    let bytes: Data

    init(bytes: Data) {
        self.bytes = bytes
    }

    init(configuration: ReadConfiguration) throws {
        guard let data = configuration.file.regularFileContents else {
            throw CocoaError(.fileReadCorruptFile)
        }
        bytes = data
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: bytes)
    }
}
