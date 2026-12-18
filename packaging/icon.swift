// Render the macOS icon set, the About window icon or the full-bleed iOS icon.
import AppKit

func render(_ pixels: Int, ios: Bool = false) -> Data {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels,
        bitsPerSample: 8, samplesPerPixel: ios ? 3 : 4, hasAlpha: !ios, isPlanar: false,
        colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 32)!
    NSGraphicsContext.saveGraphicsState()
    defer { NSGraphicsContext.restoreGraphicsState() }
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
    let scale = CGFloat(pixels) / 1024
    NSGraphicsContext.current!.cgContext.scaleBy(x: scale, y: scale)

    let tile = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824),
                            xRadius: 185, yRadius: 185)
    let violet = NSColor(srgbRed: 0.29, green: 0.22, blue: 0.73, alpha: 1)
    let iris = NSColor(srgbRed: 0.57, green: 0.51, blue: 1, alpha: 1)
    if ios {
        let context = NSGraphicsContext.current!.cgContext
        NSGradient(starting: violet, ending: iris)!.draw(in: NSRect(x: 0, y: 0, width: 1024, height: 1024), angle: 78)
        context.translateBy(x: -64, y: -64)
        context.scaleBy(x: 1.125, y: 1.125)
    } else {
        NSGraphicsContext.saveGraphicsState()
        let shadow = NSShadow()
        shadow.shadowOffset = NSSize(width: 0, height: -15)
        shadow.shadowBlurRadius = 21
        shadow.shadowColor = NSColor.black.withAlphaComponent(0.25)
        shadow.set()
        violet.setFill()
        tile.fill()
        NSGraphicsContext.restoreGraphicsState()
        NSGradient(starting: violet, ending: iris)!.draw(in: tile, angle: 78)
        NSColor.white.withAlphaComponent(0.24).setStroke()
        tile.lineWidth = 6
        tile.stroke()
    }

    let ring = NSBezierPath()
    ring.appendArc(withCenter: CGPoint(x: 512, y: 512), radius: 263,
                   startAngle: 60, endAngle: 365)
    ring.lineCapStyle = .round
    ring.lineWidth = 66
    NSColor.white.withAlphaComponent(0.95).setStroke()
    ring.stroke()
    let tick = NSBezierPath()
    tick.move(to: CGPoint(x: 390, y: 524))
    tick.line(to: CGPoint(x: 493, y: 420))
    tick.line(to: CGPoint(x: 775, y: 704))
    tick.lineWidth = 78
    tick.lineCapStyle = .round
    tick.lineJoinStyle = .round
    NSColor.white.setStroke()
    tick.stroke()
    return bitmap.representation(using: .png, properties: [:])!
}

if CommandLine.arguments.dropFirst().first == "--about" {
    try render(256).write(to: URL(fileURLWithPath: CommandLine.arguments[2]))
    exit(0)
}

if CommandLine.arguments.contains("--ios") {
    let assets = URL(fileURLWithPath: "ios/Todos/Assets.xcassets")
    try render(1024, ios: true).write(to: assets.appendingPathComponent("AppIcon.appiconset/AppIcon.png"))
    try render(92 * 3, ios: true).write(to: assets.appendingPathComponent("AboutIcon.imageset/AboutIcon.png"))
    exit(0)
}

for size in [16, 32, 128, 256, 512] {
    for scale in [1, 2] {
        let suffix = scale == 1 ? "" : "@2x"
        let name = "target/Todos.iconset/icon_\(size)x\(size)\(suffix).png"
        try render(size * scale).write(to: URL(fileURLWithPath: name))
    }
}
