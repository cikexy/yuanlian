// Draws the YuanLian app icon (1024x1024 PNG) using AppKit.
// Usage: swift make-icon.swift <output.png>
import AppKit

let output = CommandLine.arguments.count > 1 ? CommandLine.arguments[1] : "icon-1024.png"
let size: CGFloat = 1024
let image = NSImage(size: NSSize(width: size, height: size))
image.lockFocus()

// Transparent canvas, then a macOS-style rounded-square plate.
NSColor.clear.setFill()
NSRect(x: 0, y: 0, width: size, height: size).fill()

let plate = NSRect(x: 64, y: 64, width: size - 128, height: size - 128)
let platePath = NSBezierPath(roundedRect: plate, xRadius: 190, yRadius: 190)
NSGraphicsContext.current?.saveGraphicsState()
platePath.addClip()
let gradient = NSGradient(colors: [
    NSColor(calibratedRed: 0.10, green: 0.62, blue: 0.60, alpha: 1.0),
    NSColor(calibratedRed: 0.03, green: 0.30, blue: 0.42, alpha: 1.0),
    NSColor(calibratedRed: 0.02, green: 0.07, blue: 0.15, alpha: 1.0),
])!
gradient.draw(in: plate, angle: -62)
// Soft highlight arc in the upper-right corner.
let glow = NSBezierPath(ovalIn: NSRect(x: 500, y: 540, width: 640, height: 640))
NSColor(calibratedWhite: 1.0, alpha: 0.08).setFill()
glow.fill()
NSGraphicsContext.current?.restoreGraphicsState()

// Thin inner border for definition on light backgrounds.
NSColor(calibratedWhite: 1.0, alpha: 0.16).setStroke()
let border = NSBezierPath(roundedRect: plate.insetBy(dx: 6, dy: 6), xRadius: 184, yRadius: 184)
border.lineWidth = 8
border.stroke()

// "远" glyph.
let font = NSFont(name: "PingFang SC Semibold", size: 500)
    ?? NSFont(name: "Hiragino Sans GB W6", size: 500)
    ?? NSFont.boldSystemFont(ofSize: 500)
let text = NSAttributedString(string: "远", attributes: [
    .font: font,
    .foregroundColor: NSColor(calibratedWhite: 1.0, alpha: 0.97),
])
let bounds = text.size()
text.draw(at: NSPoint(x: (size - bounds.width) / 2, y: (size - bounds.height) / 2 - 6))

// Small teal status dot in the lower-right of the plate, hinting at "connected".
let dotRect = NSRect(x: 700, y: 176, width: 132, height: 132)
NSColor(calibratedWhite: 1.0, alpha: 0.92).setFill()
NSBezierPath(ovalIn: dotRect.insetBy(dx: -14, dy: -14)).fill()
NSColor(calibratedRed: 0.18, green: 0.83, blue: 0.75, alpha: 1.0).setFill()
NSBezierPath(ovalIn: dotRect).fill()

image.unlockFocus()

guard let tiff = image.tiffRepresentation,
      let rep = NSBitmapImageRep(data: tiff),
      let png = rep.representation(using: .png, properties: [:]) else {
    fputs("failed to render icon\n", stderr)
    exit(1)
}
try! png.write(to: URL(fileURLWithPath: output))
print("wrote \(output)")
