import XCTest

final class PickerTests: XCTestCase {
    @MainActor private func navigate(_ path: [String], in app: XCUIApplication) {
        let location = app.cells["DOC.sidebar.item.On My iPad"]
        XCTAssertTrue(location.waitForExistence(timeout: 10))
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

    @MainActor private func confirmFilesAndDestination(in app: XCUIApplication) {
        let open = app.buttons["Open"]
        XCTAssertTrue(open.waitForExistence(timeout: 8), app.debugDescription)
        XCTAssertTrue(open.isEnabled)
        open.tap()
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

    @MainActor func testCancelFilesPicker() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["Choose files…"].tap()
        let cancel = app.buttons["Cancel"].firstMatch
        XCTAssertTrue(cancel.waitForExistence(timeout: 30), app.debugDescription)
        cancel.tap()
        XCTAssertTrue(app.staticTexts["Cancelled."].waitForExistence(timeout: 8))
    }
    @MainActor func testIndividualPartsOutOfOrder() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["Choose files…"].tap()
        navigate(["complete"], in: app)
        for number in ["003", "001", "002"] {
            let file = app.cells.matching(NSPredicate(format: "label BEGINSWITH %@", "mobile.zip." + number)).firstMatch
            XCTAssertTrue(file.waitForExistence(timeout: 8))
            file.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.24)).tap()
        }
        confirmFilesAndDestination(in: app)
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format:"label BEGINSWITH %@", "Saved Extracted")).firstMatch.waitForExistence(timeout: 15), app.debugDescription)
    }

    @MainActor func testCreateFromFiles() throws {
        let app = XCUIApplication()
        app.launch()
        app.buttons["Compress"].tap()
        app.buttons["Choose files…"].tap()
        navigate(["create"], in: app)
        let file = app.cells.matching(NSPredicate(format: "identifier BEGINSWITH %@ OR label BEGINSWITH %@", "hello", "hello")).firstMatch
        XCTAssertTrue(file.waitForExistence(timeout: 8), app.debugDescription)
        if !file.exists { return }
        file.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.24)).tap()
        confirmFilesAndDestination(in: app)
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
