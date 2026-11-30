// macOS window capture helper for stage-2 evidence.
//
// Safety contract:
// - accepts only a target PID (no arbitrary window id / region);
// - checks Screen Recording permission with CGPreflightScreenCaptureAccess()
//   and never calls the requesting variant, so no permission dialog is shown;
// - lists windows, keeps only normal (layer 0) on-screen windows owned by the
//   given PID, then captures the largest one by `screencapture -l <window id>`;
// - does not activate, move, resize, or otherwise touch any window.
//
// Usage:
//   window_capture --check          # permission only, no capture
//   window_capture <pid> <out.png>  # capture one window of that PID
//
// Build through `capture_window.sh`, which keeps Swift module caches inside the
// repository so the agent sandbox does not write into /var/folders.

import CoreGraphics
import Foundation

func fail(_ message: String, _ code: Int32) -> Never {
    FileHandle.standardError.write((message + "\n").data(using: .utf8)!)
    exit(code)
}

func run(_ executable: String, _ arguments: [String]) -> (Int32, String) {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: executable)
    process.arguments = arguments
    let pipe = Pipe()
    process.standardOutput = pipe
    process.standardError = pipe
    do {
        try process.run()
    } catch {
        return (-1, "spawn failed: \(error)")
    }
    process.waitUntilExit()
    let data = pipe.fileHandleForReading.readDataToEndOfFile()
    return (process.terminationStatus, String(data: data, encoding: .utf8) ?? "")
}

func beUInt32(_ data: Data, _ offset: Int) -> UInt32 {
    let b0 = UInt32(data[offset])
    let b1 = UInt32(data[offset + 1])
    let b2 = UInt32(data[offset + 2])
    let b3 = UInt32(data[offset + 3])
    return (b0 << 24) | (b1 << 16) | (b2 << 8) | b3
}

let arguments = CommandLine.arguments

if arguments.count == 2 && arguments[1] == "--check" {
    let granted = CGPreflightScreenCaptureAccess()
    print("screen_recording=\(granted ? "granted" : "denied")")
    exit(granted ? 0 : 3)
}

guard arguments.count == 3,
      let pid = Int32(arguments[1]),
      pid > 0
else {
    fail("usage: window_capture --check | <pid> <output.png>", 2)
}
let outputPath = arguments[2]

guard CGPreflightScreenCaptureAccess() else {
    print("screen_recording=denied")
    fail("screen recording permission is not granted; do not retry automatically", 3)
}

let options: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
guard let rawWindows = CGWindowListCopyWindowInfo(options, kCGNullWindowID) as? [[String: Any]] else {
    fail("window_list_failed", 4)
}

struct Candidate {
    let id: CGWindowID
    let area: CGFloat
    let bounds: CGRect
    let name: String
}

var candidates: [Candidate] = []
for info in rawWindows {
    guard let ownerPid = (info[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value,
          ownerPid == pid
    else { continue }
    guard let layer = (info[kCGWindowLayer as String] as? NSNumber)?.intValue,
          layer == 0
    else { continue }
    guard let windowNumber = (info[kCGWindowNumber as String] as? NSNumber)?.uint32Value,
          let boundsDictionary = info[kCGWindowBounds as String] as? [String: Any]
    else { continue }
    let bounds = CGRect(dictionaryRepresentation: boundsDictionary as CFDictionary) ?? .zero
    guard bounds.width >= 2, bounds.height >= 2 else { continue }
    let name = info[kCGWindowName as String] as? String ?? ""
    candidates.append(
        Candidate(
            id: windowNumber,
            area: bounds.width * bounds.height,
            bounds: bounds,
            name: name
        )
    )
}

guard let chosen = candidates.max(by: { $0.area < $1.area }) else {
    fail("no on-screen layer-0 window for pid \(pid)", 4)
}

print("owner_pid=\(pid)")
print("window_count=\(candidates.count)")
print("chosen_window_id=\(chosen.id)")
print("window_name=\(chosen.name.isEmpty ? "<unnamed>" : chosen.name)")
print(
    "bounds=\(Int(chosen.bounds.origin.x)),\(Int(chosen.bounds.origin.y)),"
        + "\(Int(chosen.bounds.width)),\(Int(chosen.bounds.height))"
)

let capture = run(
    "/usr/sbin/screencapture",
    ["-x", "-o", "-l", String(chosen.id), outputPath]
)
guard capture.0 == 0 else {
    fail("screencapture_failed status=\(capture.0) output=\(capture.1)", 5)
}

guard let png = FileManager.default.contents(atPath: outputPath),
      png.count > 24,
      Array(png.prefix(8)) == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
else {
    fail("capture is missing or not a PNG: \(outputPath)", 5)
}

let width = beUInt32(png, 16)
let height = beUInt32(png, 20)
let hash = run("/usr/bin/shasum", ["-a", "256", outputPath])
let sha256 = hash.1.split(separator: " ").first.map(String.init) ?? "unavailable"

print("output=\(outputPath)")
print("bytes=\(png.count)")
print("width=\(width)")
print("height=\(height)")
print("sha256=\(sha256)")
print("screen_recording=granted")
