import Darwin
import Foundation
import XCTest

final class WorkflowTests: XCTestCase {
    func testCancelledJobRejectsWork() throws {
        let job = ArchiveJob()
        XCTAssertTrue(job.cancel())
        XCTAssertTrue(job.cancel())
        XCTAssertThrowsError(try job.run(.browse, input: .documents([]), destination: nil, password: "")) {
            XCTAssertTrue($0 is CancellationError)
        }
    }

    func testInputValidation() throws {
        let file = URL(fileURLWithPath: "/one.zip")
        let other = URL(fileURLWithPath: "/two.zip")
        for (input, password, expected) in [
            (ArchiveInput.documents([]), "", "Choose between 1 and 4096 files."),
            (.documents(Array(repeating: file, count: 4097)), "", "Choose between 1 and 4096 files."),
            (.documents([URL(fileURLWithPath: "/.001"), URL(fileURLWithPath: "/.002")]), "", "Select one archive or the numbered parts of one archive."),
            (.documents([URL(fileURLWithPath: "/one.zip.000"), URL(fileURLWithPath: "/one.zip.001")]), "", "Select one archive or the numbered parts of one archive."),
            (.documents([file]), "\0", "The password contains an unsupported character."),
            (.documents([file, file]), "", "Invalid or duplicate input filename."),
            (.documents([file, other]), "", "Select one archive or the numbered parts of one archive."),
            (.documents([URL(fileURLWithPath: "/one.zip.001"), URL(fileURLWithPath: "/two.zip.002"),
                         URL(fileURLWithPath: "/one.zip.003")]), "", "Select one archive or the numbered parts of one archive.")
        ] {
            XCTAssertThrowsError(try ArchiveJob().run(.browse, input: input, destination: nil, password: password)) {
                XCTAssertEqual($0.localizedDescription, expected)
            }
        }
    }

    func testStaleFolderSelectionAndNonRegularInput() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let directory = root.appendingPathComponent("folder", isDirectory: true)
        try manager.createDirectory(at: directory, withIntermediateDirectories: false)
        XCTAssertEqual(try browseInputFolder(root), [])
        XCTAssertThrowsError(try ArchiveJob().run(.browse, input: .folder(root, "missing.zip"), destination: nil, password: "")) {
            XCTAssertEqual($0.localizedDescription, "The selected archive is no longer in the folder.")
        }
        XCTAssertThrowsError(try ArchiveJob().run(.compress, input: .documents([directory]), destination: root, password: "")) {
            XCTAssertEqual($0.localizedDescription, "Choose regular files.")
        }
        let target = root.appendingPathComponent("payload.txt")
        try Data("payload".utf8).write(to: target)
        let link = root.appendingPathComponent("link.txt")
        try manager.createSymbolicLink(at: link, withDestinationURL: target)
        XCTAssertEqual(try browseInputFolder(root), ["payload.txt"])
        XCTAssertThrowsError(try ArchiveJob().run(.compress, input: .documents([link]), destination: root, password: "")) {
            XCTAssertEqual($0.localizedDescription, "Choose regular files.")
        }
        XCTAssertFalse(manager.fileExists(atPath: root.appendingPathComponent("Archive.zip").path))
        let unsafe = root.appendingPathComponent("bad\\name.zip.001")
        try Data([1, 2, 3]).write(to: unsafe)
        XCTAssertThrowsError(try ArchiveJob().run(.browse, input: .folder(root, unsafe.lastPathComponent), destination: nil, password: "")) {
            XCTAssertEqual($0.localizedDescription, "Invalid or duplicate input filename.")
        }
    }

    func testStagingDoesNotReplaceCaseCollidingInput() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let firstFolder = root.appendingPathComponent("first", isDirectory: true)
        let secondFolder = root.appendingPathComponent("second", isDirectory: true)
        try manager.createDirectory(at: firstFolder, withIntermediateDirectories: false)
        try manager.createDirectory(at: secondFolder, withIntermediateDirectories: false)
        let first = firstFolder.appendingPathComponent("Payload.txt")
        let second = secondFolder.appendingPathComponent("payload.txt")
        let original = Data("original".utf8)
        let other = Data("other".utf8)
        try original.write(to: first)
        try other.write(to: second)
        let input = ArchiveInput.documents([first, second])
        let archive = root.appendingPathComponent("Archive.zip")
        let alternate = firstFolder.appendingPathComponent("payload.txt")
        let probe = open(alternate.path, O_WRONLY | O_CREAT | O_EXCL, 0o666)
        let probeError = errno
        if probe < 0 {
            XCTAssertEqual(probeError, EEXIST)
            XCTAssertThrowsError(try ArchiveJob().run(.compress, input: input, destination: root, password: "")) {
                XCTAssertEqual($0.localizedDescription, "Cannot prepare an input file.")
            }
            XCTAssertFalse(manager.fileExists(atPath: archive.path))
        } else {
            XCTAssertEqual(close(probe), 0)
            try manager.removeItem(at: alternate)
            XCTAssertEqual(try ArchiveJob().run(.compress, input: input, destination: root, password: ""), "Saved Archive.zip.")
            XCTAssertEqual(try ArchiveJob().run(.extract, input: .documents([archive]), destination: root, password: ""), "Saved Extracted.")
            XCTAssertEqual(try Data(contentsOf: root.appendingPathComponent("Extracted/Payload.txt")), original)
            XCTAssertEqual(try Data(contentsOf: root.appendingPathComponent("Extracted/payload.txt")), other)
        }
        XCTAssertEqual(try Data(contentsOf: first), original)
        XCTAssertEqual(try Data(contentsOf: second), other)
    }

    func testPublicationNamesAndLateCancellation() throws {
        let manager = FileManager.default
        let root = manager.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try manager.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? manager.removeItem(at: root) }
        let file = root.appendingPathComponent("payload.txt")
        let payload = Data("CrateZip phase 9 cancellation fixture".utf8)
        try payload.write(to: file)
        let job = ArchiveJob()
        XCTAssertEqual(try job.run(.compress, input: .documents([file]), destination: root, password: ""), "Saved Archive.zip.")
        XCTAssertFalse(job.cancel())
        let output = root.appendingPathComponent("Archive.zip")
        XCTAssertTrue(manager.fileExists(atPath: output.path))
        XCTAssertEqual(try Data(contentsOf: file), payload)
        let originalArchive = try Data(contentsOf: output)
        let filesBeforeBrowse = try Set(manager.contentsOfDirectory(atPath: root.path))
        let listing = try ArchiveJob().run(.browse, input: .documents([output]), destination: nil, password: "")
        XCTAssertTrue(listing.contains("payload.txt"))
        XCTAssertEqual(try Set(manager.contentsOfDirectory(atPath: root.path)), filesBeforeBrowse)
        XCTAssertThrowsError(try ArchiveJob().run(.extract, input: .documents([output]), destination: nil, password: "")) {
            XCTAssertEqual($0.localizedDescription, "Choose a destination folder.")
        }
        XCTAssertEqual(try Set(manager.contentsOfDirectory(atPath: root.path)), filesBeforeBrowse)
        let occupied = root.appendingPathComponent("ARCHIVE 3.ZIP")
        try payload.write(to: occupied)
        XCTAssertEqual(try ArchiveJob().run(.compress, input: .documents([file]), destination: root, password: ""), "Saved Archive 2.zip.")
        XCTAssertEqual(try ArchiveJob().run(.compress, input: .documents([file]), destination: root, password: ""), "Saved Archive 4.zip.")
        XCTAssertEqual(try Data(contentsOf: occupied), payload)
        XCTAssertEqual(try Data(contentsOf: output), originalArchive)
        for folder in ["Extracted", "Extracted 2"] {
            XCTAssertEqual(try ArchiveJob().run(.extract, input: .documents([output]), destination: root, password: ""), "Saved \(folder).")
            XCTAssertEqual(try Data(contentsOf: root.appendingPathComponent("\(folder)/payload.txt")), payload)
        }
    }
}
