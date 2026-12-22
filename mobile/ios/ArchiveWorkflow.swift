import Darwin
import Foundation

struct ArchiveOperation: CaseIterable, Hashable, Identifiable, Sendable {
    static let browse = Self(rawValue: 2, title: "Browse", takesArchive: true, outputName: nil)
    static let extract = Self(rawValue: 0, title: "Extract", takesArchive: true, outputName: "Extracted")
    static let compress = Self(rawValue: 1, title: "Compress", takesArchive: false, outputName: "Archive.zip")
    static let allCases = [browse, extract, compress]

    fileprivate let rawValue: Int32
    let title: String
    let takesArchive: Bool
    let outputName: String?
    var id: Int32 { rawValue }
}

enum ArchiveInput: Sendable {
    case documents([URL])
    case folder(URL, String)

    var displayedNames: [String] {
        switch self {
        case .documents(let urls): urls.map(\.lastPathComponent)
        case .folder(_, let name): [name]
        }
    }
}

struct WorkflowError: LocalizedError {
    let text: String
    init(_ text: String) { self.text = text }
    var errorDescription: String? { text }
}

final class ArchiveJob: @unchecked Sendable {
    private enum State { case running, cancelled, publishing }

    private let lock = NSLock()
    private var state = State.running
    private let control = seven_ios_control_new()

    deinit { seven_ios_control_free(control) }

    func cancel() -> Bool {
        lock.withLock {
            if state == .publishing { return false }
            state = .cancelled
            seven_ios_control_cancel(control)
            return true
        }
    }

    private func check(beginningPublication: Bool = false) throws {
        try lock.withLock {
            if state == .cancelled { throw CancellationError() }
            if beginningPublication { state = .publishing }
        }
    }

    func run(_ operation: ArchiveOperation, input: ArchiveInput, destination: URL?, password: String) throws -> String {
        try check()
        guard !password.contains("\0") else {
            throw WorkflowError("The password contains an unsupported character.")
        }
        let manager = FileManager.default
        let work = manager.temporaryDirectory.appendingPathComponent("CrateZip-\(UUID())", isDirectory: true)
        try manager.createDirectory(at: work, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: work) }
        let sources = work.appendingPathComponent("input", isDirectory: true)
        try manager.createDirectory(at: sources, withIntermediateDirectories: false)
        let first = try stageInput(input, into: sources, operation: operation)
        let source = operation.takesArchive ? sources.appendingPathComponent(first) : sources
        let result = work.appendingPathComponent(operation.outputName ?? "Extracted")
        let message = execute(operation, source: source, result: result, password: password)
        try check()
        if message.hasPrefix("Error:") { throw WorkflowError(message) }
        if operation.outputName == nil { return message }
        guard manager.fileExists(atPath: result.path) else { throw WorkflowError(message) }
        guard let destination else { throw WorkflowError("Choose a destination folder.") }

        return try publish(result, destination: destination)
    }

    private func stageInput(_ input: ArchiveInput, into sources: URL, operation: ArchiveOperation) throws -> String {
        switch input {
        case .documents(let documents):
            return try stage(documents, into: sources, requireVolumeFamily: operation.takesArchive)
        case .folder(let folder, let name):
            return try withAccess(to: folder) {
                var files = try listFolder(folder)
                guard let index = files.firstIndex(where: { $0.lastPathComponent == name }) else {
                    throw WorkflowError("The selected archive is no longer in the folder.")
                }
                let selected = files[index]
                let related: [URL] = volumeStem(name).map { shared in
                    files.remove(at: index)
                    return files.filter { volumeStem($0.lastPathComponent) == shared }
                } ?? []
                // Folder selection already established the numbered family.
                return try stage([selected] + related, into: sources, requireVolumeFamily: false)
            }
        }
    }

    private func execute(_ operation: ArchiveOperation, source: URL, result: URL, password: String) -> String {
        source.path.withCString { a in
            result.path.withCString { b in
                password.withCString { p in
                    var request = CrateZipArchiveRequest(
                        mode: operation.rawValue, source: a, destination: b, password: p, control: control
                    )
                    let text = seven_ios_run_request(&request)
                    defer { seven_ios_free(text) }
                    return String(cString: text)
                }
            }
        }
    }

    private func publish(_ result: URL, destination: URL) throws -> String {
        let manager = FileManager.default
        let label = result.lastPathComponent
        return try withAccess(to: destination) {
            try coordinated(destination, writing: true) { parent in
                let staging = parent.appendingPathComponent(".CrateZip-staging-\(UUID())")
                do {
                    try manager.copyItem(at: result, to: staging)
                    let output = try availableName(label, in: parent)
                    try check(beginningPublication: true)
                    try manager.moveItem(at: staging, to: parent.appendingPathComponent(output))
                    return "Saved \(output)."
                } catch {
                    if manager.fileExists(atPath: staging.path) {
                        do {
                            try manager.removeItem(at: staging)
                        } catch {
                            throw WorkflowError("The provider could not remove staging item \(staging.lastPathComponent).")
                        }
                    }
                    throw error
                }
            }
        }
    }

    private func availableName(_ label: String, in parent: URL) throws -> String {
        let names = Set(try FileManager.default.contentsOfDirectory(atPath: parent.path).map { $0.lowercased() })
        let stem = (label as NSString).deletingPathExtension
        let suffix = label.dropFirst(stem.count)
        var output = label
        var number = 2
        while names.contains(output.lowercased()) {
            output = "\(stem) \(number)\(suffix)"
            number += 1
        }
        return output
    }

    private func stage(_ files: [URL], into folder: URL, requireVolumeFamily: Bool) throws -> String {
        guard (1...4096).contains(files.count) else {
            throw WorkflowError("Choose between 1 and 4096 files.")
        }
        try check()
        let names = files.map(\.lastPathComponent)
        try validateInputs(names, requireVolumeFamily: requireVolumeFamily)
        var remaining = 256 * 1024 * 1024
        for (item, name) in zip(files, names) {
            try check()
            remaining = try copyInput(item, to: folder.appendingPathComponent(name), remaining: remaining)
        }
        return names[0]
    }

    private func validateInputs(_ names: [String], requireVolumeFamily: Bool) throws {
        var validNames = Set<String>(minimumCapacity: names.count)
        validNames.formUnion(names.lazy.filter(validInputName))
        guard validNames.count == names.count else {
            throw WorkflowError("Invalid or duplicate input filename.")
        }
        guard requireVolumeFamily else { return }
        let stem = volumeStem(names[0])
        guard names.dropFirst().allSatisfy({ stem != nil && volumeStem($0) == stem }) else {
            throw WorkflowError("Select one archive or the numbered parts of one archive.")
        }
    }

    private func copyInput(_ item: URL, to output: URL, remaining: Int) throws -> Int {
        try withAccess(to: item) {
            try coordinated(item) { input in
                guard try isRegularInputFile(input) else {
                    throw WorkflowError("Choose regular files.")
                }
                let descriptor = open(output.path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0o666)
                guard descriptor >= 0 else { throw WorkflowError("Cannot prepare an input file.") }
                let writer = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
                defer { try? writer.close() }
                let reader = try FileHandle(forReadingFrom: input)
                defer { try? reader.close() }
                return try copyBytes(reader, to: writer, remaining: remaining)
            }
        }
    }

    private func copyBytes(_ reader: FileHandle, to writer: FileHandle, remaining: Int) throws -> Int {
        var budget = remaining
        while true {
            try check()
            let bytes = try reader.read(upToCount: 64 * 1024) ?? Data()
            guard !bytes.isEmpty else { return budget }
            guard bytes.count <= budget else {
                throw WorkflowError("The selected files exceed the storage limit.")
            }
            try writer.write(contentsOf: bytes)
            budget -= bytes.count
        }
    }

}

private let invalidInputCharacters = CharacterSet(charactersIn: "/\\\0")

private func validInputName(_ name: String) -> Bool {
    !["", ".", ".."].contains(name) && name.rangeOfCharacter(from: invalidInputCharacters) == nil
}

func browseInputFolder(_ folder: URL) throws -> [String] {
    try withAccess(to: folder) { try listFolder(folder).map(\.lastPathComponent).sorted() }
}

private let regularInputKeys: Set<URLResourceKey> = [.isRegularFileKey, .isSymbolicLinkKey]

private func isRegularInputFile(_ url: URL) throws -> Bool {
    let values = try url.resourceValues(forKeys: regularInputKeys)
    return values.isRegularFile == true && values.isSymbolicLink != true
}

private func listFolder(_ folder: URL) throws -> [URL] {
    try coordinated(folder) { parent in
        let children = try FileManager.default.contentsOfDirectory(at: parent, includingPropertiesForKeys: Array(regularInputKeys))
        guard children.count <= 4096 else { throw WorkflowError("The folder has too many entries.") }
        return try children.filter(isRegularInputFile)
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
    guard let result else { throw WorkflowError("The file provider did not grant access.") }
    return try result.get()
}
