// Draws the background of the disk image window: the icon's blue-hour sky and
// ridges, and between the two icons a line that touches a circle around the
// amber dot, which is the mark's own construction.
//
//   swift make-background.swift <scale> <out.png> [<app icon.png> <app name>]
//
// With an app icon it also draws both icons and their labels where Finder
// puts them. That picture is for looking at a layout and is never shipped.
// scripts/make-dmg-background.sh runs this at 2x.
//
// The numbers under "Layout" are also the arguments that package-release.sh
// gives Chromium's generate_dsstore.py. Change them in both places.

import AppKit
import CoreGraphics
import CoreText
import Foundation

// Layout, in points. Finder's Iloc is the centre of an icon. The window opens
// on the top left 640 by 400 points.
let width: CGFloat = 640
let height: CGFloat = 440
// Finder pins the picture to the top left and paints white around it, whatever
// background colour the window asks for. Window managers and people make the
// window larger, so the night goes on to the right and below.
let canvas = CGSize(width: 3456, height: 2160)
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

    // Sky: the icon's four stops, ending at the horizon. `start` is how far
    // along them the top of a column is. The slant lets the light lean to the
    // right of the pass. Beyond the pass it turns over and the night returns.
    let points = horizon / 0.907
    func start(_ x: CGFloat) -> CGFloat {
        let slope: CGFloat = 0.000915
        let line = (min(x, 420) - width * 0.42) * slope
        guard x > 420 else { return line }
        let bend = min(x - 420, 120)
        let top = line + slope * (bend - bend * bend / 240)
        let u = max(0, min((x - 540) / 520, 1))
        return top - 0.40 * (3 * u * u - 2 * u * u * u)
    }
    for x in 0..<Int(canvas.width) {
        context.saveGState()
        context.clip(to: CGRect(x: x, y: 0, width: 1, height: Int(height)))
        context.drawLinearGradient(
            gradient([
                (0.00, rgb(0x0E1328)),
                (0.42, rgb(0x1A2450)),
                (0.74, rgb(0x3A4275)),
                (0.90, rgb(0x6F6586)),
                (1.00, rgb(0xA98A8C)),
            ]),
            start: CGPoint(x: 0, y: -start(CGFloat(x)) * points),
            end: CGPoint(x: 0, y: (1 - start(CGFloat(x))) * points),
            options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
        context.restoreGState()
    }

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
    for i in 0..<150 + Int(150 * (canvas.width - width) / width) {
        let x = i < 150 ? sequence.next() * width
            : width + sequence.next() * (canvas.width - width)
        let y = sequence.next() * 236
        let size = 0.35 + pow(sequence.next(), 3) * 1.0
        let fade = 1 - y / 250
        let alpha = (0.18 + sequence.next() * 0.62) * fade
        let warm = sequence.next() > 0.88
        context.setFillColor(rgb(warm ? 0xF6D9A6 : cream, alpha))
        context.fillEllipse(in: CGRect(x: x - size, y: y - size, width: size * 2, height: size * 2))
    }

    // The last light sits low in the pass. Each successive shoulder hides
    // some of the haze behind it.
    var fog = Sequence(state: 0xFADE)
    func mist(_ x: CGFloat, _ y: CGFloat, _ rx: CGFloat, _ ry: CGFloat,
              _ color: UInt32, _ opacity: CGFloat) {
        context.saveGState()
        context.translateBy(x: x, y: y)
        context.scaleBy(x: rx, y: ry)
        context.drawRadialGradient(
            gradient([(0, rgb(color, opacity)), (0.48, rgb(color, opacity * 0.46)),
                      (0.80, rgb(color, opacity * 0.08)), (1, rgb(color, 0))]),
            startCenter: .zero, startRadius: 0, endCenter: .zero, endRadius: 1, options: [])
        // Short, translucent strokes break up the smooth pools of light.
        for _ in 0..<85 {
            let u = fog.next() - 0.5
            let v = fog.next() - 0.5
            let a = opacity * 0.065 * (1 - 4 * u * u) * (1 - 4 * v * v)
            context.setFillColor(rgb(cream, a))
            context.fillEllipse(in: CGRect(x: u, y: v, width: fog.next() * 0.24, height: 0.055))
        }
        context.restoreGState()
    }

    // Compose the large shapes in window points. Displace midpoints on
    // progressively smaller scales to break up the skyline.
    var terrain = Sequence(state: 0xB10E)
    var forest = Sequence(state: 0xF175)
    var beyond = Sequence(state: 0x5EA)
    func ridge(_ near: [(CGFloat, CGFloat)], _ roughness: CGFloat,
               _ top: UInt32, _ bottom: UInt32, trees: CGFloat = 0) {
        // Past the window's edge the shoulders rise and fall around the same
        // height, drawn from sequences of their own.
        var points = near
        let level = near.map { $0.1 }.reduce(0, +) / CGFloat(near.count)
        let swing = (near.map { $0.1 }.max()! - near.map { $0.1 }.min()!) / 2
        var side: CGFloat = 1
        while points.last!.0 < canvas.width {
            points.append((points.last!.0 + 60 + beyond.next() * 90,
                           level + side * swing * (0.25 + beyond.next() * 0.6)))
            side = -side
        }
        let path = CGMutablePath()
        let canopy = CGMutablePath()
        path.move(to: CGPoint(x: 0, y: canvas.height))
        path.addLine(to: CGPoint(x: 0, y: points[0].1))

        // On the near slopes, trace both sides of a tapering crown.
        func pine(at u: CGFloat, base v: CGFloat) {
            let h = trees * (0.2 + 0.8 * pow(forest.next(), 3))
            let x = u + forest.next() - 0.5
            canopy.move(to: CGPoint(x: x, y: v - h))
            for side: CGFloat in [1, -1] {
                for i in 1...12 {
                    let t = CGFloat(side > 0 ? i : 13 - i) / 12
                    let r = h * t * (0.05 + forest.next() * 0.19)
                    canopy.addLine(to: CGPoint(x: x + side * r, y: v - h + t * h))
                }
            }
            canopy.closeSubpath()
        }

        func segment(_ x: CGFloat, _ y: CGFloat, _ u: CGFloat, _ v: CGFloat) {
            let span = u - x
            if span > 1 {
                let mid = (x + u) / 2
                let lift = (terrain.next() - 0.5) * roughness * pow(span, 0.65)
                let h = (y + v) / 2 + lift
                segment(x, y, mid, h)
                segment(mid, h, u, v)
            } else {
                let tip = min(trees, 2) * terrain.next()
                path.addLine(to: CGPoint(x: u, y: v - tip))
                if trees > 2, forest.next() > 0.4 {
                    pine(at: u, base: v)
                }
            }
        }
        for (a, b) in zip(near, near.dropFirst()) {
            segment(a.0, a.1, b.0, b.1)
        }
        let (inside, trunks) = (terrain, forest)
        for (a, b) in zip(points, points.dropFirst()).dropFirst(near.count - 1) {
            segment(a.0, a.1, b.0, b.1)
        }
        (terrain, forest) = (inside, trunks)
        path.addLine(to: CGPoint(x: points.last!.0, y: canvas.height))
        path.closeSubpath()
        context.saveGState()
        context.addPath(path)
        context.addPath(canopy)
        context.clip()
        let crest = near.map { $0.1 }.min()!
        context.drawLinearGradient(
            gradient([(0, rgb(top)), (1, rgb(bottom))]),
            start: CGPoint(x: 0, y: crest), end: CGPoint(x: 0, y: crest + 60),
            options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
        context.restoreGState()
    }

    mist(376, 325, 306, 58, 0xFFD2A2, 0.83)
    ridge([(0, 310), (89, 307), (159, 316), (222, 303), (255, 311), (287, 309),
           (335, 320), (403, 301), (421, 305), (457, 295), (527, 309), (640, 303)],
          0.69, 0x796D94, 0xE0AC9E)
    mist(342, 322, 253, 44, 0xFFB584, 0.58)
    ridge([(0, 308), (67, 291), (133, 304), (214, 325), (252, 320), (317, 331),
           (375, 324), (448, 309), (490, 314), (594, 292), (640, 297)],
          0.59, 0x494F84, 0xAC93AD)
    mist(370, 339, 259, 38, 0xFFBEA1, 0.47)
    ridge([(0, 301), (112, 329), (175, 319), (231, 329), (308, 348),
           (405, 335), (467, 322), (533, 323), (640, 298)],
          0.44, 0x34427B, 0x8287B0, trees: 1)
    mist(305, 354, 260, 27, 0xF7C6BE, 0.36)

    // The lake catches the light from the pass. The nearer ridges cover
    // the ends of the reflection and form the shoreline.
    let shore: CGFloat = 351
    context.drawLinearGradient(
        gradient([(0, rgb(0xA294AD)), (1, rgb(0x3D4B78))]),
        start: CGPoint(x: 0, y: shore), end: CGPoint(x: 0, y: 393),
        options: [.drawsAfterEndLocation])
    mist(341, 355, 98, 37, 0xFFCFAC, 0.64)
    var light = Sequence(state: 0xAFFE)
    for _ in 0..<550 {
        let y = light.next() * 42
        let x = 334 + (light.next() - 0.5) * 310
        let strength = 1 - abs(x - 334) / 160
        context.setFillColor(rgb(light.next() > 0.3 ? 0xFFE8C6 : 0x414768, 0.32 * strength))
        context.fill(CGRect(x: x, y: shore + y, width: 2 + light.next() * 23, height: 0.45))
    }

    ridge([(0, 320), (83, 339), (139, 348), (260, 375), (407, 370), (482, 350),
           (524, 338), (564, 328), (640, 309)],
          0.32, 0x2A356A, 0x6979A9, trees: 1.5)
    mist(346, 362, 242, 14, 0xDAC1CE, 0.13)
    ridge([(0, 312), (67, 331), (137, 342), (211, 357), (307, 382), (409, 385),
           (487, 376), (512, 352), (640, 337)],
          0.33, 0x202C5A, 0x465889, trees: 3.5)
    mist(230, 382, 222, 24, 0x9199CA, 0.31)
    ridge([(0, 349), (94, 368), (141, 369), (280, 388), (347, 381),
           (446, 363), (488, 361), (560, 346), (640, 333)],
          0.32, 0x182452, 0x273668, trees: 5)
    ridge([(0, 361), (79, 379), (140, 376), (274, 394), (345, 393),
           (447, 385), (566, 378), (640, 369)],
          0.40, 0x151E40, 0x0E132A, trees: 13)

    // Below the trees lies still water. It holds a little of the sky and the
    // stars, and goes dark towards the viewer.
    let bank: CGFloat = height + 20
    context.saveGState()
    context.clip(to: CGRect(x: 0, y: bank, width: canvas.width, height: canvas.height - bank))
    context.drawLinearGradient(
        gradient([(0, rgb(0x0E132A)), (0.16, rgb(0x18224C)), (0.42, rgb(0x131B3C)), (1, rgb(0x0B0F20))]),
        start: CGPoint(x: 0, y: bank), end: CGPoint(x: 0, y: canvas.height), options: [])
    var water = Sequence(state: 0x1A6E)
    for _ in 0..<900 {
        let y = bank + 40 + pow(water.next(), 1.6) * (canvas.height - bank)
        let x = water.next() * canvas.width
        let fade = 1 - (y - bank) / (canvas.height - bank)
        let size = 0.4 + pow(water.next(), 3) * 0.9
        context.setFillColor(rgb(water.next() > 0.85 ? 0xF6D9A6 : cream, 0.34 * fade * water.next()))
        context.fillEllipse(in: CGRect(x: x - size * 2.4, y: y - size * 0.6,
                                       width: size * 4.8, height: size * 1.2))
    }
    context.restoreGState()

    // Fade the grain into the sky and foreground. Use point coordinates
    // so the same marks appear in both resolutions of the TIFF.
    var grain = Sequence(state: 0xD057)
    for i in 0..<Int(64000 * canvas.width / width) {
        let x = i < 64000 ? width * grain.next()
            : width + (canvas.width - width) * grain.next()
        let offset = 2 * grain.next() - 1
        let y = 343 + 76 * offset
        let alpha = 0.021 * (1 - offset * offset)
        context.setFillColor(rgb(grain.next() < 0.5 ? cream : 0x10152D, alpha))
        context.fill(CGRect(x: x, y: y, width: 0.7, height: 0.5))
    }

    // Away from the pass the hills lie in the dark as well.
    context.saveGState()
    context.clip(to: CGRect(x: width, y: 0, width: canvas.width - width, height: height))
    context.drawLinearGradient(
        gradient([(0, rgb(0x0E1328, 0)), (0.35, rgb(0x0E1328, 0.24)), (1, rgb(0x0E1328, 0.60))]),
        start: CGPoint(x: width, y: 0), end: CGPoint(x: width + 900, y: 0),
        options: [.drawsAfterEndLocation])
    context.restoreGState()

    // The corners of the window it opens in fall off a little. In a larger
    // window that shade must not end in an edge, so it fades out on its own.
    context.saveGState()
    context.beginTransparencyLayer(in: CGRect(x: 0, y: 0, width: width + 200, height: height + 60), auxiliaryInfo: nil)
    context.drawRadialGradient(
        gradient([(0, rgb(0x080B18, 0)), (0.7, rgb(0x080B18, 0)), (1, rgb(0x080B18, 0.34))]),
        startCenter: CGPoint(x: width / 2, y: 180), startRadius: 0,
        endCenter: CGPoint(x: width / 2, y: 180), endRadius: 420,
        options: [.drawsAfterEndLocation])
    context.setBlendMode(.destinationIn)
    for (start, end) in [(CGPoint(x: width - 130, y: 0), CGPoint(x: width + 200, y: 0)),
                         (CGPoint(x: 0, y: 400), CGPoint(x: 0, y: height + 60))] {
        context.drawLinearGradient(
            gradient([(0, rgb(0, 1)), (0.5, rgb(0, 0.5)), (1, rgb(0, 0))]),
            start: start, end: end, options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    }
    context.endTransparencyLayer()
    context.restoreGState()

    // Finder writes the names of the icons in black over any picture, in light
    // and dark mode.
    for centre in [appCentre, linkCentre] {
        let plate = CGRect(x: centre.x - 58, y: centre.y + iconSize / 2 + 8, width: 116, height: 22)
        context.setFillColor(rgb(cream, 0.66))
        context.addPath(CGPath(roundedRect: plate, cornerWidth: 11, cornerHeight: 11, transform: nil))
        context.fillPath()
    }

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
let pixelsWide = Int(canvas.width * CGFloat(scale))
let pixelsHigh = Int(canvas.height * CGFloat(scale))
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
            weight: .regular, color: rgb(0x000000), tracking: 0, in: context)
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
bitmap.size = canvas
try bitmap.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: arguments[2]))
