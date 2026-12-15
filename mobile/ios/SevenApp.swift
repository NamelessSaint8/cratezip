import SwiftUI
import UniformTypeIdentifiers

@_silgen_name("seven_ios_run")
func archiveRun(_ mode: Int32, _ source: UnsafePointer<CChar>, _ destination: UnsafePointer<CChar>, _ password: UnsafePointer<CChar>) -> UnsafeMutablePointer<CChar>
@_silgen_name("seven_ios_free")
func archiveFree(_ value: UnsafeMutablePointer<CChar>)

@main struct SevenApp: App {
    var body: some Scene { WindowGroup { ArchiveView() } }
}

struct ArchiveView: View {
    @State private var files: [URL] = []
    @State private var pickInput = false
    @State private var pickOutput = false
    @State private var compress = false
    @State private var password = ""
    @State private var busy = false
    @State private var status = "Choose an archive or the files to compress."
    var body: some View {
        NavigationStack {
            Form {
                Picker("Operation", selection: $compress) {
                    Text("Extract").tag(false); Text("Compress").tag(true)
                }.pickerStyle(.segmented).disabled(busy)
                Button("Browse Files…") { pickInput = true }.disabled(busy)
                if !files.isEmpty {
                    Text(files.map(\.lastPathComponent).joined(separator: "\n"))
                }
                if !compress {
                    Text("For split archives, select every numbered part from the same folder.")
                    SecureField("ZIP password (optional)", text: $password)
                }
                Button("Choose destination folder…") { pickOutput = true }
                    .disabled(files.isEmpty || busy)
                Text(status).accessibilityAddTraits(.updatesFrequently)
            }.navigationTitle("Seven")
            .fileImporter(isPresented: $pickInput, allowedContentTypes: [.item], allowsMultipleSelection: true) {
                switch $0 { case .success(let urls): files = urls; case .failure(let e): status = e.localizedDescription }
            }
            .fileImporter(isPresented: $pickOutput, allowedContentTypes: [.folder], allowsMultipleSelection: false) {
                switch $0 {
                case .success(let urls): if let folder = urls.first { run(folder) }
                case .failure(let e): status = e.localizedDescription
                }
            }
        }
    }
    private func run(_ folder: URL) {
        let input = files, packing = compress, secret = password
        guard !input.isEmpty else { return }
        guard !secret.contains("\0") else { status = "The password contains an unsupported character."; return }
        password = ""; busy = true; status = "Working…"
        Task {
            let result = await Task.detached(priority: .userInitiated) {
                do {
                    let manager = FileManager.default
                    let work = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString)
                    try manager.createDirectory(at: work, withIntermediateDirectories: false)
                    defer { try? manager.removeItem(at: work) }
                    let scoped = folder.startAccessingSecurityScopedResource()
                    defer { if scoped { folder.stopAccessingSecurityScopedResource() } }
                    for item in input {
                        let access = item.startAccessingSecurityScopedResource()
                        defer { if access { item.stopAccessingSecurityScopedResource() } }
                        try manager.copyItem(at: item, to: work.appendingPathComponent(item.lastPathComponent))
                    }
                    let names = input.map(\.lastPathComponent).sorted()
                    let first = names[0]
                    if !packing && names.count > 1 {
                        func stem(_ name: String) -> String? {
                            guard let dot = name.lastIndex(of: ".") else { return nil }
                            let suffix = name[name.index(after: dot)...]
                            guard suffix.count >= 3, let volume = Int(suffix), volume > 0 else { return nil }
                            return String(name[..<dot])
                        }
                        guard let base = stem(first), names.allSatisfy({ stem($0) == base }) else {
                            return "Select only numbered parts of the same archive."
                        }
                    }
                    let src = packing ? work : work.appendingPathComponent(first)
                    let label = packing ? "Archive.zip" : "Extracted"
                    var destination = folder.appendingPathComponent(label)
                    var number = 2
                    while manager.fileExists(atPath: destination.path) {
                        destination = folder.appendingPathComponent(packing ? "Archive \(number).zip" : "Extracted \(number)")
                        number += 1
                    }
                    return src.path.withCString { a in destination.path.withCString { b in secret.withCString { p in
                        let result = archiveRun(packing ? 1 : 0, a, b, p)
                        defer { archiveFree(result) }
                        return String(cString: result)
                    }}}
                } catch { return error.localizedDescription }
            }.value
            status = result; busy = false
        }
    }
}
