import SwiftUI
import UniformTypeIdentifiers

@main struct CrateZipApp: App {
    var body: some Scene { WindowGroup { ArchiveView() } }
}

private enum PickerPurpose {
    case files, sourceFolder, destination
}

private struct FolderSelection: Identifiable {
    let folder: URL
    let names: [String]
    var id: URL { folder }
}

private struct ArchiveListing {
    let summary: String
    let entries: [String]

    init(_ text: String) {
        let lines = text.components(separatedBy: "\n")
        summary = lines[0]
        entries = Array(lines.dropFirst())
    }
}

struct ArchiveView: View {
    @Environment(\.horizontalSizeClass) private var sizeClass
    @State private var operation: ArchiveOperation = .extract
    @State private var pickerPurpose: PickerPurpose = .files
    @State private var presentingPicker = false
    @State private var input: ArchiveInput?
    @State private var listing: ArchiveListing?
    @State private var folderSelection: FolderSelection?
    @State private var busy = false
    @State private var password = ""
    @State private var job: ArchiveJob?
    @State private var status = "Choose an archive to get started."

    var body: some View {
        let choosesFiles = pickerPurpose == .files
        NavigationStack {
            Group {
                if sizeClass == .regular && operation.takesArchive {
                    HStack(spacing: 0) {
                        Form { controls }.frame(width: 340)
                        Divider()
                        Form { contents }
                    }
                } else {
                    Form {
                        controls
                        contents
                    }
                }
            }
            .navigationTitle("CrateZip")
            .onChange(of: operation) { _, _ in
                select(nil, status: "")
            }
            .fileImporter(
                isPresented: $presentingPicker,
                allowedContentTypes: choosesFiles ? [.item] : [.folder],
                allowsMultipleSelection: choosesFiles
            ) { result in
                do {
                    selected(try result.get())
                } catch {
                    status = error.localizedDescription
                }
            } onCancellation: {
                status = "Cancelled."
            }
            .sheet(item: $folderSelection) { selected in
                NavigationStack {
                    List(selected.names, id: \.self) { name in
                        Button(name) {
                            select(.folder(selected.folder, name), status: "Archive selected.")
                            folderSelection = nil
                        }
                    }
                    .navigationTitle("Choose an archive or numbered part")
                    .toolbar {
                        Button("Cancel") {
                            folderSelection = nil
                            status = "Cancelled."
                        }
                    }
                }
            }
        }
    }

    private var controls: some View {
        Section {
            Group {
                Picker("Workspace", selection: $operation) {
                    Text("Open archive").tag(ArchiveOperation.extract)
                    Text("Create ZIP").tag(ArchiveOperation.compress)
                }
                .pickerStyle(.segmented)
                Button(operation.takesArchive ? "Choose archive…" : "Choose files…") { pick(.files) }
                if operation.takesArchive {
                    Button("Choose source folder…") { pick(.sourceFolder) }
                    SecureField("Archive password (optional)", text: $password).disabled(input == nil)
                    Button("Browse archive") { run(.browse, destination: nil, showListing) }
                        .disabled(input == nil)
                }
                if let input {
                    Text(input.displayedNames.joined(separator: "\n"))
                }
                Button("Choose destination folder…") { pick(.destination) }.disabled(input == nil)
            }.disabled(busy)
            if let job {
                Button("Cancel") {
                    if job.cancel() { status = "Cancelling…" }
                }
            }
            Text(status).accessibilityAddTraits(.updatesFrequently)
        }
    }

    private var contents: some View {
        listing.map { listing in
            Section("Archive contents") {
                ForEach(listing.entries.indices, id: \.self) { index in
                    Text(listing.entries[index]).textSelection(.enabled)
                }
            }
        }
    }

    private func showListing(_ message: String) {
        let result = ArchiveListing(message)
        listing = result
        status = result.summary
    }

    private func select(_ source: ArchiveInput?, status message: String) {
        input = source
        listing = nil
        password = ""
        status = message
    }

    private func pick(_ purpose: PickerPurpose) {
        pickerPurpose = purpose
        presentingPicker = true
    }

    private func selected(_ urls: [URL]) {
        guard let first = urls.first else { return }
        switch pickerPurpose {
        case .files:
            select(.documents(urls), status: "Files selected.")
        case .sourceFolder:
            perform("Reading folder…") {
                let names = try await Task.detached { try browseInputFolder(first) }.value
                if names.isEmpty {
                    status = "No files in the selected folder."
                } else {
                    folderSelection = FolderSelection(folder: first, names: names)
                }
            }
        case .destination:
            run(operation, destination: first) { status = $0 }
        }
    }

    private func run(_ mode: ArchiveOperation, destination: URL?,
                     _ completed: @escaping @MainActor (String) -> Void) {
        guard let input, !busy else { return }
        let secret = password
        password = ""
        let running = ArchiveJob()
        perform("Working…", job: running) {
            let message = try await Task.detached(priority: .userInitiated) {
                try running.run(mode, input: input, destination: destination, password: secret)
            }.value
            completed(message)
        }
    }

    private func perform(_ initialStatus: String, job running: ArchiveJob? = nil,
                         _ use: @escaping @MainActor () async throws -> Void) {
        busy = true
        job = running
        status = initialStatus
        Task {
            defer {
                busy = false
                job = nil
            }
            do {
                try await use()
            } catch is CancellationError {
                status = "Cancelled."
            } catch {
                status = error.localizedDescription
            }
        }
    }
}
