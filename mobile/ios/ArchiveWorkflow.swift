import Foundation

@_silgen_name("seven_ios_control_new")
private func archiveControlNew() -> OpaquePointer
@_silgen_name("seven_ios_control_cancel")
private func archiveControlCancel(_ control: OpaquePointer)
@_silgen_name("seven_ios_control_free")
private func archiveControlFree(_ control: OpaquePointer)
@_silgen_name("seven_ios_run")
private func archiveRun(
    _ mode: Int32, _ source: UnsafePointer<CChar>, _ destination: UnsafePointer<CChar>,
    _ password: UnsafePointer<CChar>, _ control: OpaquePointer
) -> UnsafeMutablePointer<CChar>
@_silgen_name("seven_ios_free")
private func archiveFree(_ value: UnsafeMutablePointer<CChar>)

enum ArchiveOperation: Int32, CaseIterable, Identifiable, Sendable {
    case browse = 2, extract = 0, compress = 1
    var id: Self { self }
    var title: String {
        switch self {
        case .browse: "Browse"
        case .extract: "Extract"
        case .compress: "Compress"
        }
    }
}

enum ArchiveInput: Sendable {
    case documents([URL])
    case folder(URL, String)
}

enum WorkflowError: LocalizedError {
    case message(String)
    var errorDescription: String? {
        switch self { case .message(let text): text }
    }
}

final class ArchiveJob: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var publishing = false
    private let control = archiveControlNew()

    deinit { archiveControlFree(control) }

    func cancel() -> Bool {
        lock.lock()
        defer { lock.unlock() }
        if publishing { return false }
        cancelled = true
        archiveControlCancel(control)
        return true
    }

    func check() throws {
        lock.lock()
        defer { lock.unlock() }
        if cancelled { throw CancellationError() }
    }

    private func beginPublication() throws {
        lock.lock()
        defer { lock.unlock() }
        if cancelled { throw CancellationError() }
        publishing = true
    }

    func run(_ operation: ArchiveOperation, input: ArchiveInput, destination: URL?, password: String) throws -> String {
        try check()
        guard !password.contains("\0") else {
            throw WorkflowError.message("The password contains an unsupported character.")
        }
        let manager = FileManager.default
        let work = manager.temporaryDirectory.appendingPathComponent("CrateZip-\(UUID())", isDirectory: true)
        try manager.createDirectory(at: work, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: work) }
        let sources = work.appendingPathComponent("input", isDirectory: true)
        try manager.createDirectory(at: sources, withIntermediateDirectories: false)
        let first: String
        switch input {
        case .documents(let documents):
            first = try stage(documents, into: sources, operation: operation)
        case .folder(let folder, let name):
            first = try withAccess(to: folder) {
                let files = try listFolder(folder)
                guard let selected = files.first(where: { $0.lastPathComponent == name }) else {
                    throw WorkflowError.message("The selected archive is no longer in the folder.")
                }
                let stem = volumeStem(name)
                let related = files.filter {
                    $0 != selected && stem != nil && volumeStem($0.lastPathComponent) == stem
                }
                return try stage([selected] + related, into: sources, operation: operation)
            }
        }
        let source = operation == .compress ? sources : sources.appendingPathComponent(first)
        let label = operation == .compress ? "Archive.zip" : "Extracted"
        let result = work.appendingPathComponent(label)
        let message = source.path.withCString { a in
            result.path.withCString { b in
                password.withCString { p in
                    let text = archiveRun(operation.rawValue, a, b, p, control)
                    defer { archiveFree(text) }
                    return String(cString: text)
                }
            }
        }
        try check()
        if message.hasPrefix("Error:") || !FileManager.default.fileExists(atPath: result.path) && operation != .browse {
            throw WorkflowError.message(message)
        }
        if operation == .browse { return message }
        guard let destination else { throw WorkflowError.message("Choose a destination folder.") }

        return try withAccess(to: destination) {
            try coordinated(destination, writing: true) { parent in
                let staging = parent.appendingPathComponent(".CrateZip-staging-\(UUID())")
                do {
                    try manager.copyItem(at: result, to: staging)
                    let existing = try manager.contentsOfDirectory(atPath: parent.path)
                    let names = Set(existing.map { $0.lowercased() })
                    var output = label
                    for number in 2...(names.count + 2) {
                        if !names.contains(output.lowercased()) { break }
                        output = operation == .compress ? "Archive \(number).zip" : "Extracted \(number)"
                    }
                    try beginPublication()
                    try manager.moveItem(at: staging, to: parent.appendingPathComponent(output))
                    return "Saved \(output)."
                } catch {
                    if manager.fileExists(atPath: staging.path) {
                        do {
                            try manager.removeItem(at: staging)
                        } catch {
                            throw WorkflowError.message("The provider could not remove staging item \(staging.lastPathComponent).")
                        }
                    }
                    throw error
                }
            }
        }
    }

    private func stage(_ files: [URL], into folder: URL, operation: ArchiveOperation) throws -> String {
        guard let first = files.first, files.count <= 4096 else {
            throw WorkflowError.message("Choose between 1 and 4096 files.")
        }
        var names = Set<String>()
        let stem = volumeStem(first.lastPathComponent)
        var remaining = 256 * 1024 * 1024
        for item in files {
            try check()
            let name = item.lastPathComponent
            guard !name.isEmpty, name != ".", name != "..", !name.contains("/"), !name.contains("\\"),
                  !name.contains("\0"), names.insert(name).inserted else {
                throw WorkflowError.message("Invalid or duplicate input filename.")
            }
            if operation != .compress && files.count > 1 && (stem == nil || volumeStem(name) != stem) {
                throw WorkflowError.message("Select one archive or the numbered parts of one archive.")
            }
            try withAccess(to: item) {
                try coordinated(item) { input in
                    let values = try input.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
                    guard values.isRegularFile == true, values.isSymbolicLink != true else {
                        throw WorkflowError.message("Choose regular files.")
                    }
                    let output = folder.appendingPathComponent(name)
                    guard !FileManager.default.fileExists(atPath: output.path),
                          FileManager.default.createFile(atPath: output.path, contents: nil) else {
                        throw WorkflowError.message("Cannot prepare an input file.")
                    }
                    let reader = try FileHandle(forReadingFrom: input)
                    defer { try? reader.close() }
                    let writer = try FileHandle(forWritingTo: output)
                    defer { try? writer.close() }
                    repeat {
                        try check()
                        guard let bytes = try reader.read(upToCount: 64 * 1024), !bytes.isEmpty else { break }
                        guard bytes.count <= remaining else {
                            throw WorkflowError.message("The selected files exceed the storage limit.")
                        }
                        try writer.write(contentsOf: bytes)
                        remaining -= bytes.count
                    } while true
                }
            }
        }
        return first.lastPathComponent
    }
}

func browseInputFolder(_ folder: URL) throws -> [String] {
    try withAccess(to: folder) { try listFolder(folder).map(\.lastPathComponent).sorted() }
}

private func listFolder(_ folder: URL) throws -> [URL] {
    try coordinated(folder) { parent in
        let keys: Set<URLResourceKey> = [.isRegularFileKey, .isSymbolicLinkKey]
        let children = try FileManager.default.contentsOfDirectory(at: parent, includingPropertiesForKeys: Array(keys))
        guard children.count <= 4096 else { throw WorkflowError.message("The folder has too many entries.") }
        return try children.filter {
            let values = try $0.resourceValues(forKeys: keys)
            return values.isRegularFile == true && values.isSymbolicLink != true
        }
    }
}

private func volumeStem(_ filename: String) -> String? {
    guard let dot = filename.lastIndex(of: "."), dot > filename.startIndex else { return nil }
    let digits = filename[filename.index(after: dot)...].utf8
    guard digits.count >= 3, digits.allSatisfy({ (48...57).contains($0) }),
          digits.contains(where: { $0 != 48 }) else { return nil }
    return String(filename[..<dot])
}

private func withAccess<T>(to url: URL, _ use: () throws -> T) rethrows -> T {
    let scoped = url.startAccessingSecurityScopedResource()
    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
    return try use()
}

private func coordinated<T>(_ url: URL, writing: Bool = false, _ use: (URL) throws -> T) throws -> T {
    let coordinator = NSFileCoordinator()
    var accessError: NSError?
    var result: Result<T, Error>?
    let access = { (granted: URL) in result = Result { try use(granted) } }
    withoutActuallyEscaping(access) { accessor in
        if writing {
            coordinator.coordinate(writingItemAt: url, options: .forMerging, error: &accessError, byAccessor: accessor)
        } else {
            coordinator.coordinate(readingItemAt: url, options: [], error: &accessError, byAccessor: accessor)
        }
    }
    if let accessError { throw accessError }
    guard let result else { throw WorkflowError.message("The file provider did not grant access.") }
    return try result.get()
}
