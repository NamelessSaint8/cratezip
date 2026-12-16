import SwiftUI
import UniformTypeIdentifiers

@main struct CrateZipApp: App {
    var body: some Scene { WindowGroup { ArchiveView() } }
}

private enum PickerPurpose {
    case files, sourceFolder, destination
}

struct ArchiveView: View {
    @State private var operation: ArchiveOperation = .extract
    @State private var pickerPurpose: PickerPurpose = .files
    @State private var presentingPicker = false
    @State private var input: ArchiveInput?
    @State private var displayedNames: [String] = []
    @State private var folder: URL?
    @State private var folderNames: [String] = []
    @State private var presentingFolder = false
    @State private var scanning = false
    @State private var password = ""
    @State private var job: ArchiveJob?
    @State private var status = "Choose an archive or the files to compress."

    var body: some View {
        NavigationStack {
            Form {
                Picker("Operation", selection: $operation) {
                    ForEach(ArchiveOperation.allCases) { mode in Text(mode.title).tag(mode) }
                }
                .pickerStyle(.segmented)
                .disabled(job != nil || scanning)
                .onChange(of: operation) { _, _ in
                    input = nil
                    displayedNames = []
                }
                Button("Choose files…") { pick(.files) }.disabled(job != nil || scanning)
                if operation != .compress {
                    Button("Choose source folder…") { pick(.sourceFolder) }.disabled(job != nil || scanning)
                    SecureField("Archive password (optional)", text: $password).disabled(job != nil)
                }
                if !displayedNames.isEmpty {
                    Text(displayedNames.joined(separator: "\n"))
                }
                if operation == .browse {
                    Button("Browse archive") { run(destination: nil) }.disabled(input == nil || job != nil || scanning)
                } else {
                    Button("Choose destination folder…") { pick(.destination) }.disabled(input == nil || job != nil || scanning)
                }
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
                allowedContentTypes: pickerPurpose == .files ? [.item] : [.folder],
                allowsMultipleSelection: pickerPurpose == .files
            ) { result in
                switch result {
                case .success(let urls): selected(urls)
                case .failure(let error): status = error.localizedDescription
                }
            } onCancellation: {
                status = "Cancelled."
            }
            .sheet(isPresented: $presentingFolder) {
                NavigationStack {
                    List(folderNames, id: \.self) { name in
                        Button(name) {
                            if let folder {
                                input = .folder(folder, name)
                                displayedNames = [name]
                                status = "Archive selected."
                            }
                            presentingFolder = false
                        }
                    }
                    .navigationTitle("Choose an archive or numbered part")
                    .toolbar {
                        Button("Cancel") {
                            presentingFolder = false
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
            displayedNames = urls.map(\.lastPathComponent)
            status = "Files selected."
        case .sourceFolder:
            scanning = true
            status = "Reading folder…"
            Task {
                let result = await Task.detached {
                    Result { try browseInputFolder(first) }
                }.value
                scanning = false
                switch result {
                case .success(let names):
                    if names.isEmpty {
                        status = "No files in the selected folder."
                    } else {
                        folder = first
                        folderNames = names
                        presentingFolder = true
                    }
                case .failure(let error): status = error.localizedDescription
                }
            }
        case .destination:
            run(destination: first)
        }
    }

    private func run(destination: URL?) {
        guard let input, job == nil else { return }
        let mode = operation
        let secret = password
        password = ""
        let running = ArchiveJob()
        job = running
        status = "Working…"
        Task {
            let result = await Task.detached(priority: .userInitiated) {
                Result { try running.run(mode, input: input, destination: destination, password: secret) }
            }.value
            job = nil
            switch result {
            case .success(let message): status = message
            case .failure(is CancellationError): status = "Cancelled."
            case .failure(let error): status = error.localizedDescription
            }
        }
    }
}
