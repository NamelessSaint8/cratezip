import XCTest

final class PickerTests: XCTestCase {
    @MainActor private func navigate(_ path: [String], in app: XCUIApplication) {
        let location = app.cells["DOC.sidebar.item.On My iPad"]
        XCTAssertTrue(location.waitForExistence(timeout: 25), app.debugDescription)
        location.tap()
        let appFolder = app.cells["CrateZip, Container"].firstMatch
        guard appFolder.waitForExistence(timeout: 8) else {
            XCTFail("Missing CrateZip in On My iPad")
            return
        }
        appFolder.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.24)).tap()
        for folder in ["Phase6-Fixture"] + path {
            let item = app.cells["\(folder), Folder"].firstMatch
            XCTAssertTrue(item.waitForExistence(timeout: 8), "Missing folder \(folder)")
            if item.exists {
                item.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.24)).tap()
                let title = app.buttons["\(folder), Actions Menu"]
                XCTAssertTrue(title.waitForExistence(timeout: 10), "Did not enter \(folder)")
            }
        }
    }

    @MainActor private func openFolder(_ path: [String], in app: XCUIApplication) {
        navigate(path, in: app)
        let open = app.buttons["Open"]
        XCTAssertTrue(open.waitForExistence(timeout: 8))
        XCTAssertTrue(open.isEnabled)
        open.tap()
    }

    @MainActor private func chooseDestination(in app: XCUIApplication, after status: String) {
        XCTAssertTrue(app.staticTexts[status].waitForExistence(timeout: 20), app.debugDescription)
        let destination = app.buttons["Choose destination folder…"]
        let ready = NSPredicate(format: "exists == true AND enabled == true AND hittable == true")
        expectation(for: ready, evaluatedWith: destination)
        waitForExpectations(timeout: 20)
        destination.tap()
    }

    @MainActor private func selectFile(_ file: XCUIElement, in app: XCUIApplication) {
        guard file.waitForExistence(timeout: 8) else {
            XCTFail("Missing file in picker: \(app.debugDescription)")
            return
        }
        file.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.24)).tap()
        let selected = XCTNSPredicateExpectation(predicate: NSPredicate(format: "exists == true AND selected == true"), object: file)
        XCTAssertEqual(XCTWaiter.wait(for: [selected], timeout: 30), .completed, app.debugDescription)
    }

    @MainActor private func confirmFilesAndDestination(in app: XCUIApplication, selected files: [XCUIElement]) {
        let open = app.buttons["Open"]
        let status = app.staticTexts["Files selected."]
        let selectionIsPresent = { files.allSatisfy { $0.exists && $0.isSelected } }
        let ready = NSPredicate(format: "exists == true AND enabled == true AND hittable == true")
        let openReady = XCTNSPredicateExpectation(predicate: ready, object: open)
        guard selectionIsPresent(), XCTWaiter.wait(for: [openReady], timeout: 8) == .completed else {
            XCTFail("Selected files or Open button unavailable: \(app.debugDescription)")
            return
        }
        open.tap()
        // If the real picker remains open with the selection intact, the first tap did not dismiss it.
        if !open.waitForNonExistence(timeout: 8), !status.exists,
           ready.evaluate(with: open), selectionIsPresent() {
            open.tap()
        }
        guard open.waitForNonExistence(timeout: 20) else {
            XCTFail("The file picker did not dismiss: \(app.debugDescription)")
            return
        }
        chooseDestination(in: app, after: "Files selected.")
        openFolder(["destination"], in: app)
    }

    @MainActor func testFolderGrantedRoundtripAndMissingPart() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["Choose source folder…"].tap()
        openFolder(["complete"], in: app)
        let second = app.buttons["mobile.zip.002"]
        XCTAssertTrue(second.waitForExistence(timeout: 10))
        second.tap()
        chooseDestination(in: app, after: "Archive selected.")
        openFolder(["destination"], in: app)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format:"label BEGINSWITH %@", "Saved Extracted")).firstMatch.waitForExistence(timeout: 15), app.debugDescription)
        app.buttons["Choose source folder…"].tap()
        openFolder(["missing-middle"], in: app)
        let third = app.buttons["mobile.zip.003"]
        XCTAssertTrue(third.waitForExistence(timeout: 10))
        third.tap()
        chooseDestination(in: app, after: "Archive selected.")
        openFolder(["destination"], in: app)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format:"label CONTAINS %@", "Missing volume 002")).firstMatch.waitForExistence(timeout: 15), app.debugDescription)
    }

    @MainActor func testBrowseGrantedFolderAfterCancellingSelection() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["Choose source folder…"].tap()
        openFolder(["complete"], in: app)
        let part = app.buttons["mobile.zip.002"]
        XCTAssertTrue(part.waitForExistence(timeout: 10))
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.staticTexts["Cancelled."].waitForExistence(timeout: 10))
        let browse = app.buttons["Browse archive"]
        XCTAssertFalse(browse.isEnabled)

        app.buttons["Choose source folder…"].tap()
        openFolder(["complete"], in: app)
        XCTAssertTrue(part.waitForExistence(timeout: 10))
        part.tap()
        XCTAssertTrue(app.staticTexts["Archive selected."].waitForExistence(timeout: 20))
        let ready = NSPredicate(format: "exists == true AND enabled == true AND hittable == true")
        expectation(for: ready, evaluatedWith: browse)
        waitForExpectations(timeout: 20)
        browse.tap()
        let listing = app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "folder/hello.txt")).firstMatch
        XCTAssertTrue(listing.waitForExistence(timeout: 15), app.debugDescription)
        app.buttons["Choose destination folder…"].tap()
        openFolder(["destination"], in: app)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "Saved Extracted")).firstMatch.waitForExistence(timeout: 15), app.debugDescription)

        app.buttons["Create ZIP"].tap()
        XCTAssertTrue(app.buttons["Choose files…"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["Choose destination folder…"].isEnabled)
        app.buttons["Open archive"].tap()
        XCTAssertTrue(browse.waitForExistence(timeout: 10))
        XCTAssertFalse(browse.isEnabled)
        XCTAssertFalse(listing.exists)
    }

    @MainActor func testCancelFilesPicker() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["Choose archive…"].tap()
        let cancel = app.buttons["Cancel"].firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 30), app.debugDescription)
        cancel.tap()
        XCTAssertTrue(app.staticTexts["Cancelled."].waitForExistence(timeout: 8))
    }
    @MainActor func testIndividualPartsOutOfOrder() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["Choose archive…"].tap()
        navigate(["complete"], in: app)
        let files = ["003", "001", "002"].map { number in
            app.cells.matching(NSPredicate(format: "label BEGINSWITH %@", "mobile.zip." + number)).firstMatch
        }
        for file in files { selectFile(file, in: app) }
        confirmFilesAndDestination(in: app, selected: files)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format:"label BEGINSWITH %@", "Saved Extracted")).firstMatch.waitForExistence(timeout: 15), app.debugDescription)
    }

    @MainActor func testCreateFromFiles() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["Create ZIP"].tap()
        app.buttons["Choose files…"].tap()
        navigate(["create"], in: app)
        let file = app.cells.matching(NSPredicate(format: "identifier BEGINSWITH %@ OR label BEGINSWITH %@", "hello", "hello")).firstMatch
        selectFile(file, in: app)
        confirmFilesAndDestination(in: app, selected: [file])
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format:"label BEGINSWITH %@", "Saved Archive")).firstMatch.waitForExistence(timeout: 15), app.debugDescription)
    }
    @MainActor func testCancelDestination() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["Choose source folder…"].tap()
        openFolder(["complete"], in: app)
        let part = app.buttons["mobile.zip.002"]
        XCTAssertTrue(part.waitForExistence(timeout: 10))
        part.tap()
        chooseDestination(in: app, after: "Archive selected.")
        let cancel = app.buttons["Cancel"].firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 30), app.debugDescription)
        cancel.tap()
        XCTAssertTrue(app.staticTexts["Cancelled."].waitForExistence(timeout: 8))
        XCTAssertTrue(app.buttons["Choose destination folder…"].isEnabled)
    }
}
