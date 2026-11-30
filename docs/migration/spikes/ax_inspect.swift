// Read-only Accessibility (AX) inspector for stage-2 evidence.
//
// Safety contract:
// - accepts only a target PID and its CGWindowID (both supplied by the caller);
// - never sends input, never focuses, never performs an AX action, never sets an
//   attribute; only AXUIElementCopyAttributeValue / CopyActionNames are used;
// - checks AXIsProcessTrusted() read-only and does not request permission;
// - selects the exact target window by title/bounds against CGWindowList, then
//   walks only that window's AX tree.
//
// Build/run through `ax_inspect.sh` so the Swift module cache stays in-repo.
//
// Usage:
//   ax_inspect --check
//   ax_inspect <pid> <window-id>

import ApplicationServices
import CoreGraphics
import Foundation

let maxDepth = 12
let maxNodes = 800

func fail(_ message: String, _ code: Int32) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(code)
}

func axValue(_ element: AXUIElement, _ attribute: String) -> CFTypeRef? {
    var value: CFTypeRef?
    let error = AXUIElementCopyAttributeValue(element, attribute as CFString, &value)
    return error == .success ? value : nil
}

func axString(_ element: AXUIElement, _ attribute: String) -> String? {
    guard let value = axValue(element, attribute) else { return nil }
    return value as? String
}

func axBool(_ element: AXUIElement, _ attribute: String) -> Bool? {
    guard let value = axValue(element, attribute) as? NSNumber else { return nil }
    return value.boolValue
}

func axFrame(_ element: AXUIElement) -> CGRect? {
    guard let positionValue = axValue(element, kAXPositionAttribute),
          let sizeValue = axValue(element, kAXSizeAttribute),
          CFGetTypeID(positionValue) == AXValueGetTypeID(),
          CFGetTypeID(sizeValue) == AXValueGetTypeID()
    else { return nil }
    var position = CGPoint.zero
    var size = CGSize.zero
    guard AXValueGetValue(positionValue as! AXValue, .cgPoint, &position),
          AXValueGetValue(sizeValue as! AXValue, .cgSize, &size)
    else { return nil }
    return CGRect(origin: position, size: size)
}

func axActions(_ element: AXUIElement) -> [String] {
    var names: CFArray?
    guard AXUIElementCopyActionNames(element, &names) == .success else { return [] }
    return names as? [String] ?? []
}

// Swift 6.4 silently bridges some AX CFArrays to an empty [AXUIElement]; read
// the CFArray directly so children are not lost (a first pass showed only the
// native window chrome because of this).
func axChildren(_ element: AXUIElement, _ attribute: String = kAXChildrenAttribute) -> [AXUIElement] {
    guard let raw = axValue(element, attribute),
          CFGetTypeID(raw) == CFArrayGetTypeID()
    else { return [] }
    let array = raw as! CFArray
    var children: [AXUIElement] = []
    children.reserveCapacity(CFArrayGetCount(array))
    for index in 0..<CFArrayGetCount(array) {
        children.append(
            unsafeBitCast(CFArrayGetValueAtIndex(array, index), to: AXUIElement.self)
        )
    }
    return children
}

func clean(_ value: String, limit: Int = 200) -> String {
    let singleLine = value.replacingOccurrences(of: "\n", with: " ")
        .replacingOccurrences(of: "\r", with: " ")
        .replacingOccurrences(of: "\t", with: " ")
    return String(singleLine.prefix(limit))
}

func jsonLine(_ fields: [String: Any]) -> String {
    guard let data = try? JSONSerialization.data(
        withJSONObject: fields,
        options: [.sortedKeys]
    ), let text = String(data: data, encoding: .utf8)
    else { return "{}" }
    return text
}

let arguments = CommandLine.arguments

if arguments.count == 2 && arguments[1] == "--check" {
    let trusted = AXIsProcessTrusted()
    print("accessibility=\(trusted ? "granted" : "denied")")
    exit(trusted ? 0 : 3)
}

guard arguments.count == 3,
      let pid = Int32(arguments[1]), pid > 0,
      let windowId = UInt32(arguments[2]), windowId > 0
else {
    fail("usage: ax_inspect --check | <pid> <window-id>", 2)
}

guard AXIsProcessTrusted() else {
    print("accessibility=denied")
    fail("accessibility permission is not granted; do not retry automatically", 3)
}

let cgWindows = CGWindowListCopyWindowInfo(
    [.optionOnScreenOnly, .excludeDesktopElements],
    kCGNullWindowID
) as? [[String: Any]] ?? []
guard let cgTarget = cgWindows.first(where: {
    ($0[kCGWindowNumber as String] as? NSNumber)?.uint32Value == windowId
        && ($0[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid
}) else {
    fail("target window \(windowId) of pid \(pid) is not on screen", 4)
}
let cgTitle = cgTarget[kCGWindowName as String] as? String ?? ""
var cgBounds = CGRect.zero
if let boundsDictionary = cgTarget[kCGWindowBounds as String] as? [String: Any] {
    cgBounds = CGRect(dictionaryRepresentation: boundsDictionary as CFDictionary) ?? .zero
}

let app = AXUIElementCreateApplication(pid)
let axWindows = axChildren(app, kAXWindowsAttribute)
guard !axWindows.isEmpty else {
    fail("cannot read AXWindows for pid \(pid)", 5)
}

var selected: AXUIElement?
for window in axWindows {
    let title = axString(window, kAXTitleAttribute) ?? ""
    let frame = axFrame(window) ?? .zero
    let sameTitle = !cgTitle.isEmpty && title == cgTitle
    let sameFrame = abs(frame.origin.x - cgBounds.origin.x) <= 4
        && abs(frame.origin.y - cgBounds.origin.y) <= 4
        && abs(frame.width - cgBounds.width) <= 4
        && abs(frame.height - cgBounds.height) <= 4
    if sameTitle || (cgTitle.isEmpty && sameFrame) {
        selected = window
        break
    }
}
guard let window = selected else {
    fail("cannot match AX window to CG window \(windowId) (title/bounds)", 5)
}

let windowTitle = axString(window, kAXTitleAttribute) ?? cgTitle
let windowFrame = axFrame(window) ?? cgBounds
print("accessibility=granted")
print("pid=\(pid)")
print("window_id=\(windowId)")
print("window_title=\(clean(windowTitle))")
print(
    "window_frame=\(Int(windowFrame.origin.x)),\(Int(windowFrame.origin.y)),"
        + "\(Int(windowFrame.width)),\(Int(windowFrame.height))"
)
print("nodes:")

var visited = 0
var truncated = false
var stack: [(AXUIElement, Int)] = [(window, 0)]

while let (element, depth) = stack.popLast() {
    if visited >= maxNodes {
        truncated = true
        break
    }
    visited += 1

    let role = axString(element, kAXRoleAttribute) ?? ""
    var record: [String: Any] = [
        "depth": depth,
        "role": role,
    ]
    if let subrole = axString(element, kAXSubroleAttribute), !subrole.isEmpty {
        record["subrole"] = subrole
    }
    if let title = axString(element, kAXTitleAttribute), !title.isEmpty {
        record["title"] = clean(title)
    }
    if let description = axString(element, kAXDescriptionAttribute), !description.isEmpty {
        record["description"] = clean(description)
    }
    if let placeholder = axString(element, kAXPlaceholderValueAttribute), !placeholder.isEmpty {
        record["placeholder"] = clean(placeholder)
    }
    if let identifier = axString(element, kAXIdentifierAttribute), !identifier.isEmpty {
        record["identifier"] = clean(identifier)
    }
    if let frame = axFrame(element) {
        record["x"] = (frame.origin.x * 10).rounded() / 10
        record["y"] = (frame.origin.y * 10).rounded() / 10
        record["w"] = (frame.width * 10).rounded() / 10
        record["h"] = (frame.height * 10).rounded() / 10
    }
    if let enabled = axBool(element, kAXEnabledAttribute) {
        record["enabled"] = enabled
    }
    if let focused = axBool(element, kAXFocusedAttribute) {
        record["focused"] = focused
    }
    let actions = axActions(element)
    if !actions.isEmpty {
        record["actions"] = actions
    }
    // Only include visible static-text labels, never editable text-field values.
    if role == "AXStaticText" || role == "AXHeading",
       let value = axString(element, kAXValueAttribute), !value.isEmpty {
        record["label"] = clean(value)
    }

    print(jsonLine(record))

    if depth < maxDepth {
        let children = axChildren(element)
        for child in children.reversed() {
            stack.append((child, depth + 1))
        }
    }
}

if truncated {
    print(jsonLine(["truncated": true, "visited": visited]))
}
print("node_count=\(visited)")
