// A window that writes down what it hears: fixture <log> <title>. It reads commands from stdin.
import AppKit

let log = FileHandle(forWritingAtPath: CommandLine.arguments[1])!
func say(_ text: String) { log.seekToEndOfFile(); log.write((text + "\n").data(using: .utf8)!) }

class Canvas: NSView {
    var color = NSColor.orange { didSet { needsDisplay = true } }
    override var isFlipped: Bool { true }
    override func draw(_ dirty: NSRect) { color.setFill(); bounds.fill() }
    func at(_ event: NSEvent) -> String {
        let point = convert(event.locationInWindow, from: nil)
        return "\(Int(point.x.rounded())) \(Int(point.y.rounded()))"
    }
    override func mouseDown(with event: NSEvent) { say("down \(at(event)) count \(event.clickCount)") }
    override func mouseDragged(with event: NSEvent) { say("drag \(at(event))") }
    override func mouseUp(with event: NSEvent) { say("up \(at(event))") }
    override func rightMouseDown(with event: NSEvent) { say("right \(at(event))") }
    override func scrollWheel(with event: NSEvent) { say("wheel \(Int(event.scrollingDeltaY))") }
}

class Window: NSObject, NSApplicationDelegate {
    let window = NSWindow(contentRect: NSRect(x: 200, y: 200, width: 600, height: 400),
                          styleMask: [.titled, .closable, .miniaturizable, .resizable],
                          backing: .buffered, defer: false)
    let canvas = Canvas(frame: NSRect(x: 0, y: 0, width: 600, height: 250))
    let field = NSTextField(frame: NSRect(x: 20, y: 350, width: 250, height: 24))
    @objc func pressed() { say("pressed") }
    @objc func saved() { say("saved \(field.stringValue)") }
    @objc func toggled(_ box: NSButton) { say("toggled \(box.state.rawValue)") }

    func applicationDidFinishLaunching(_: Notification) {
        let menu = NSMenu(), item = NSMenuItem(), file = NSMenu(title: "File")
        let save = file.addItem(withTitle: "Save", action: #selector(saved), keyEquivalent: "s")
        save.target = self
        item.submenu = file
        menu.addItem(item)
        let edit = NSMenuItem(), editing = NSMenu(title: "Edit")
        editing.addItem(withTitle: "Select All", action: #selector(NSText.selectAll(_:)), keyEquivalent: "a")
        edit.submenu = editing
        menu.addItem(edit)
        NSApp.mainMenu = menu

        window.title = CommandLine.arguments[2]
        window.isReleasedWhenClosed = false
        let button = NSButton(title: "Press", target: self, action: #selector(pressed))
        button.frame = NSRect(x: 20, y: 300, width: 90, height: 30)
        let box = NSButton(checkboxWithTitle: "Agree", target: self, action: #selector(toggled))
        box.frame = NSRect(x: 140, y: 300, width: 90, height: 30)
        field.placeholderString = "Name"
        for view in [canvas, button, box, field] { window.contentView!.addSubview(view) }
        window.orderBack(nil)
        say("ready")
        Thread { while let line = readLine() { DispatchQueue.main.async { self.heed(line) } }
            exit(0) }.start()
    }

    func heed(_ line: String) {
        switch line {
        case "page": window.title = "Another page"; canvas.color = .purple
            for view in window.contentView!.subviews where view != canvas { view.isHidden = true }
        case "grow": window.setContentSize(NSSize(width: 700, height: 450))
        case "minimize": window.miniaturize(nil)
        default: break
        }
        DispatchQueue.main.async { say("did \(line)") }
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let delegate = Window()
app.delegate = delegate
app.run()
