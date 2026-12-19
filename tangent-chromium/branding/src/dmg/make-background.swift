// Draws the background of the disk image window: the icon's blue-hour sky and
// ridges, and between the two icons a line that touches a circle around the
// amber dot, which is the mark's own construction.
//
//   swift make-background.swift <scale> <out.png> [<app icon.png> <app name>]
//
// With an app icon it also draws both icons and their labels where Finder
// puts them. That picture is for looking at a layout and is never shipped.
// scripts/make-dmg-background.sh runs this at 1x and 2x and joins the two.
//
// The numbers under "Layout" are also the arguments that package-release.sh
// gives Chromium's generate_dsstore.py. Change them in both places.

import AppKit
import CoreGraphics
import CoreText
import Foundation

// Layout, in points. Finder's Iloc is the centre of an icon. The window shows
// the top 400 points. The picture is taller, so a title bar of another height
// uncovers more of the nearest ridge and never the end of the picture.
let width: CGFloat = 640
let height: CGFloat = 440
let iconSize: CGFloat = 128
let appCentre = CGPoint(x: 176, y: 172)
let linkCentre = CGPoint(x: 464, y: 172)

func rgb(_ hex: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(
        srgbRed: CGFloat((hex >> 16) & 0xff) / 255,
        green: CGFloat((hex >> 8) & 0xff) / 255,
        blue: CGFloat(hex & 0xff) / 255,
        alpha: alpha)
}

let cream: UInt32 = 0xFCFAF6
let amber: UInt32 = 0xF2B04B
let srgb = CGColorSpace(name: CGColorSpace.sRGB)!

func gradient(_ stops: [(CGFloat, CGColor)]) -> CGGradient {
    CGGradient(
        colorsSpace: srgb,
        colors: stops.map { $0.1 } as CFArray,
        locations: stops.map { $0.0 })!
}

// A fixed sequence, so the stars are the same in every render.
struct Sequence {
    var state: UInt64
    mutating func next() -> CGFloat {
        state = state &* 6364136223846793005 &+ 1442695040888963407
        return CGFloat((state >> 33) & 0xffffff) / CGFloat(0x1000000)
    }
}

func draw(in context: CGContext) {
    let horizon: CGFloat = 318

    // Sky: the icon's four stops, ending at the horizon.
    context.drawLinearGradient(
        gradient([
            (0.00, rgb(0x0E1328)),
            (0.42, rgb(0x1A2450)),
            (0.74, rgb(0x3A4275)),
            (0.90, rgb(0x6F6586)),
            (1.00, rgb(0xA98A8C)),
        ]),
        start: CGPoint(x: width * 0.42, y: 0),
        end: CGPoint(x: width * 0.58, y: horizon),
        options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])

    // Last light above the ridges.
    context.saveGState()
    context.translateBy(x: width / 2, y: horizon)
    context.scaleBy(x: 1, y: 0.42)
    context.drawRadialGradient(
        gradient([(0, rgb(0xE9B690, 0.50)), (0.55, rgb(0xE4B28C, 0.16)), (1, rgb(0xE4B28C, 0))]),
        startCenter: .zero, startRadius: 0,
        endCenter: .zero, endRadius: 400,
        options: [])
    context.restoreGState()

    // Stars, thinning out towards the light.
    var sequence = Sequence(state: 0x7A6E67656E74)
    for _ in 0..<150 {
        let x = sequence.next() * width
        let y = sequence.next() * 236
        let size = 0.35 + pow(sequence.next(), 3) * 1.0
        let fade = 1 - y / 250
        let alpha = (0.18 + sequence.next() * 0.62) * fade
        let warm = sequence.next() > 0.88
        context.setFillColor(rgb(warm ? 0xF6D9A6 : cream, alpha))
        context.fillEllipse(in: CGRect(x: x - size, y: y - size, width: size * 2, height: size * 2))
    }

    // Three ridges from the icon, stretched to the window.
    func ridge(_ points: (CGMutablePath) -> Void, _ top: UInt32, _ topAlpha: CGFloat,
               _ bottom: UInt32, _ bottomAlpha: CGFloat, from y0: CGFloat) {
        let path = CGMutablePath()
        points(path)
        context.saveGState()
        context.addPath(path)
        context.clip()
        context.drawLinearGradient(
            gradient([(0, rgb(top, topAlpha)), (1, rgb(bottom, bottomAlpha))]),
            start: CGPoint(x: 0, y: y0), end: CGPoint(x: 0, y: height), options: [])
        context.restoreGState()
    }
    func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
        // Icon space is 1024 wide, with its ridges between y 552 and 1056.
        CGPoint(x: x * width / 1024, y: 296 + (y - 552) * 0.23)
    }
    ridge({ path in
        path.move(to: p(-32, 664))
        path.addLine(to: p(176, 552))
        path.addQuadCurve(to: p(272, 560), control: p(224, 528))
        path.addLine(to: p(488, 696))
        path.addLine(to: p(728, 568))
        path.addQuadCurve(to: p(824, 576), control: p(776, 544))
        path.addLine(to: p(1056, 704))
        path.addLine(to: p(1056, 1400))
        path.addLine(to: p(-32, 1400))
        path.closeSubpath()
    }, 0x44518E, 0.82, 0x232D5A, 0.55, from: 296)
    ridge({ path in
        path.move(to: p(-32, 776))
        path.addLine(to: p(136, 688))
        path.addQuadCurve(to: p(248, 696), control: p(192, 664))
        path.addLine(to: p(464, 808))
        path.addLine(to: p(664, 696))
        path.addQuadCurve(to: p(776, 704), control: p(720, 672))
        path.addLine(to: p(1056, 824))
        path.addLine(to: p(1056, 1400))
        path.addLine(to: p(-32, 1400))
        path.closeSubpath()
    }, 0x2B3669, 0.95, 0x171E40, 1, from: 325)
    ridge({ path in
        path.move(to: p(-32, 872))
        path.addQuadCurve(to: p(512, 880), control: p(232, 792))
        path.addQuadCurve(to: p(1056, 848), control: p(792, 968))
        path.addLine(to: p(1056, 1400))
        path.addLine(to: p(-32, 1400))
        path.closeSubpath()
    }, 0x1B2348, 1, 0x0E132A, 1, from: 360)

    // The corners fall off a little, so the window edge does not cut the sky.
    context.drawRadialGradient(
        gradient([(0, rgb(0x080B18, 0)), (0.7, rgb(0x080B18, 0)), (1, rgb(0x080B18, 0.34))]),
        startCenter: CGPoint(x: width / 2, y: 180), startRadius: 0,
        endCenter: CGPoint(x: width / 2, y: 180), endRadius: 420,
        options: [.drawsAfterEndLocation])

    // The circle around the dot, and the line that touches it.
    let touch = CGPoint(x: width / 2, y: appCentre.y)
    let radius: CGFloat = 46
    let dot = CGPoint(x: touch.x, y: touch.y + radius)

    context.setLineCap(.round)
    context.setStrokeColor(rgb(cream, 0.30))
    context.setLineWidth(1.25)
    context.setLineDash(phase: 0, lengths: [1.5, 5])
    context.addArc(center: dot, radius: radius, startAngle: 0, endAngle: .pi * 2, clockwise: false)
    context.strokePath()
    context.setLineDash(phase: 0, lengths: [])

    let lineStart = CGPoint(x: appCentre.x + iconSize / 2 + 14, y: touch.y)
    let lineEnd = CGPoint(x: linkCentre.x - iconSize / 2 - 16, y: touch.y)
    context.setStrokeColor(rgb(cream, 0.88))
    context.setLineWidth(2.25)
    context.setLineJoin(.round)
    context.move(to: lineStart)
    context.addLine(to: lineEnd)
    context.strokePath()
    context.move(to: CGPoint(x: lineEnd.x - 9, y: lineEnd.y - 7))
    context.addLine(to: lineEnd)
    context.addLine(to: CGPoint(x: lineEnd.x - 9, y: lineEnd.y + 7))
    context.strokePath()

    // The stem, as in the mark: from the line to the dot.
    context.setStrokeColor(rgb(cream, 0.30))
    context.setLineWidth(1.25)
    context.move(to: CGPoint(x: touch.x, y: touch.y + 6))
    context.addLine(to: CGPoint(x: dot.x, y: dot.y - 10))
    context.strokePath()

    context.setFillColor(rgb(amber, 0.22))
    context.fillEllipse(in: CGRect(x: dot.x - 11, y: dot.y - 11, width: 22, height: 22))
    context.setFillColor(rgb(amber))
    context.fillEllipse(in: CGRect(x: dot.x - 5.5, y: dot.y - 5.5, width: 11, height: 11))
}

func drawText(_ string: String, centre: CGPoint, size: CGFloat, weight: NSFont.Weight,
              color: CGColor, tracking: CGFloat, in context: CGContext) {
    var font = NSFont.systemFont(ofSize: size, weight: weight)
    if let rounded = font.fontDescriptor.withDesign(.rounded),
       let roundedFont = NSFont(descriptor: rounded, size: size) {
        font = roundedFont
    }
    let text = NSAttributedString(string: string, attributes: [
        .font: font,
        .foregroundColor: NSColor(cgColor: color)!,
        .kern: tracking,
    ])
    let line = CTLineCreateWithAttributedString(text)
    let bounds = CTLineGetBoundsWithOptions(line, [])
    // Text is drawn with the y axis pointing up.
    context.saveGState()
    context.translateBy(x: centre.x - bounds.width / 2, y: centre.y)
    context.scaleBy(x: 1, y: -1)
    context.textPosition = .zero
    CTLineDraw(line, context)
    context.restoreGState()
}

let arguments = CommandLine.arguments
guard arguments.count == 3 || arguments.count == 5, let scale = Double(arguments[1]) else {
    FileHandle.standardError.write(Data("usage: make-background.swift <scale> <out.png> [<app icon.png> <app name>]\n".utf8))
    exit(2)
}
let pixelsWide = Int(width * CGFloat(scale))
let pixelsHigh = Int(height * CGFloat(scale))
let context = CGContext(
    data: nil, width: pixelsWide, height: pixelsHigh, bitsPerComponent: 8, bytesPerRow: 0,
    space: srgb, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
// Points from the top left, as Finder counts them.
context.translateBy(x: 0, y: CGFloat(pixelsHigh))
context.scaleBy(x: CGFloat(scale), y: -CGFloat(scale))
draw(in: context)
drawText(
    "Drag to Applications", centre: CGPoint(x: width / 2, y: 62), size: 15, weight: .medium,
    color: rgb(cream, 0.78), tracking: 0.4, in: context)

if arguments.count == 5 {
    func icon(_ image: CGImage, at centre: CGPoint) {
        let box = CGRect(
            x: centre.x - iconSize / 2, y: centre.y - iconSize / 2, width: iconSize, height: iconSize)
        context.saveGState()
        context.translateBy(x: box.minX, y: box.maxY)
        context.scaleBy(x: 1, y: -1)
        context.draw(image, in: CGRect(x: 0, y: 0, width: iconSize, height: iconSize))
        context.restoreGState()
    }
    func label(_ string: String, under centre: CGPoint) {
        drawText(
            string, centre: CGPoint(x: centre.x, y: centre.y + iconSize / 2 + 20), size: 12,
            weight: .regular, color: rgb(0xFFFFFF), tracking: 0, in: context)
    }
    let appIcon = NSImage(contentsOfFile: arguments[3])!
    var rect = CGRect(x: 0, y: 0, width: 512, height: 512)
    icon(appIcon.cgImage(forProposedRect: &rect, context: nil, hints: nil)!, at: appCentre)
    let folder = NSWorkspace.shared.icon(forFile: "/Applications")
    folder.size = NSSize(width: 512, height: 512)
    var folderRect = CGRect(x: 0, y: 0, width: 512, height: 512)
    icon(folder.cgImage(forProposedRect: &folderRect, context: nil, hints: nil)!, at: linkCentre)
    label(arguments[4], under: appCentre)
    label("Applications", under: linkCentre)
}

let bitmap = NSBitmapImageRep(cgImage: context.makeImage()!)
bitmap.size = NSSize(width: width, height: height)
try bitmap.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: arguments[2]))
