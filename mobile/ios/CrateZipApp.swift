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

struct ArchiveView: View {
    @State private var operation: ArchiveOperation = .extract
    @State private var pickerPurpose: PickerPurpose = .files
    @State private var presentingPicker = false
    @State private var input: ArchiveInput?
    @State private var folderSelection: FolderSelection?
    @State private var busy = false
    @State private var password = ""
    @State private var job: ArchiveJob?
    @State private var status = "Choose an archive or the files to compress."

    var body: some View {
        let choosesFiles = pickerPurpose == .files
        NavigationStack {
            Form {
                Picker("Operation", selection: $operation) {
                    ForEach(ArchiveOperation.allCases) { mode in Text(mode.title).tag(mode) }
                }
                .pickerStyle(.segmented)
                .disabled(busy)
                .onChange(of: operation) { _, _ in
                    input = nil
                }
                Button("Choose files…") { pick(.files) }.disabled(busy)
                if operation.takesArchive {
                    Button("Choose source folder…") { pick(.sourceFolder) }.disabled(busy)
                    SecureField("Archive password (optional)", text: $password).disabled(job != nil)
                }
                if let names = input?.displayedNames {
                    Text(names.joined(separator: "\n"))
                }
                Group {
                    if operation.outputName == nil {
                        Button("Browse archive") { run(destination: nil) }
                    } else {
                        Button("Choose destination folder…") { pick(.destination) }
                    }
                }.disabled(input == nil || busy)
                if let job {
                    Button("Cancel") {
                        if job.cancel() { status = "Cancelling…" }
                    }
                }
                Text(status).accessibilityAddTraits(.updatesFrequently)
            }
            .navigationTitle("CrateZip")
            .fileImporter(
                isPresented: $presentingPicker,
                allowedContentTypes: choosesFiles ? [.item] : [.folder],
                allowsMultipleSelection: choosesFiles
            ) { result in
                switch result {
                case .success(let urls): selected(urls)
                case .failure(let error): status = error.localizedDescription
                }
            } onCancellation: {
                status = "Cancelled."
            }
            .sheet(item: $folderSelection) { selected in
                NavigationStack {
                    List(selected.names, id: \.self) { name in
                        Button(name) {
                            input = .folder(selected.folder, name)
                            status = "Archive selected."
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

    private func pick(_ purpose: PickerPurpose) {
        pickerPurpose = purpose
        presentingPicker = true
    }

    private func selected(_ urls: [URL]) {
        guard let first = urls.first else { return }
        switch pickerPurpose {
        case .files:
            input = .documents(urls)
            status = "Files selected."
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
            run(destination: first)
        }
    }

    private func run(destination: URL?) {
        guard let input, !busy else { return }
        let mode = operation
        let secret = password
        password = ""
        let running = ArchiveJob()
        perform("Working…", job: running) {
            status = try await Task.detached(priority: .userInitiated) {
                try running.run(mode, input: input, destination: destination, password: secret)
            }.value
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
