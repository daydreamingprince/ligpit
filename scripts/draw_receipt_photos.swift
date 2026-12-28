import AppKit
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

// Draws the invented Philippine receipt photos used by tests/receipt_photos.rs.
// Usage: swift scripts/draw_receipt_photos.swift <output-folder>
// All shops, dates, names, amounts and references are invented. The photos are
// drawn in a 3000x4000 coordinate space and rendered natively at 1800x2400
// pixels, then stored as a 2400x1800 raster with EXIF Orientation 6 so every
// viewer presents them upright. EXIF capture dates are deliberately in
// December so the tests prove the printed November dates were read by Vision
// instead of borrowed from the file.

let W = 3000
let H = 4000
let displayW = 1800
let displayH = 2400
let storedW = 2400
let storedH = 1800

struct Seeded {
    var state: UInt64
    init(_ seed: UInt64) { state = seed &* 6364136223846793005 &+ 1442695040888963407 }

    mutating func next() -> UInt64 {
        state = state &* 6364136223846793005 &+ 1442695040888963407
        return state
    }

    mutating func unit() -> CGFloat {
        CGFloat(next() >> 11) / CGFloat(1 << 53)
    }
}

func rgb(_ r: CGFloat, _ g: CGFloat, _ b: CGFloat, _ a: CGFloat = 1) -> NSColor {
    NSColor(deviceRed: r, green: g, blue: b, alpha: a)
}

let ink = rgb(0.07, 0.07, 0.09)
let mutedInk = rgb(0.30, 0.30, 0.32)

func font(_ name: String, _ size: CGFloat, bold: Bool = false, italic: Bool = false) -> NSFont {
    guard let base = NSFont(name: name, size: size) else {
        return NSFont.systemFont(ofSize: size, weight: bold ? .bold : .regular)
    }
    var chosen = base
    if bold, let converted = NSFontManager.shared.convert(base, toHaveTrait: .boldFontMask) as NSFont? {
        chosen = converted
    }
    if italic, let converted = NSFontManager.shared.convert(chosen, toHaveTrait: .italicFontMask) as NSFont? {
        chosen = converted
    }
    return chosen
}

func fillTop(_ x: CGFloat, _ top: CGFloat, _ width: CGFloat, _ height: CGFloat, _ color: NSColor) {
    color.setFill()
    NSRect(x: x, y: CGFloat(H) - top - height, width: width, height: height).fill()
}

func roundedTop(_ x: CGFloat, _ top: CGFloat, _ width: CGFloat, _ height: CGFloat, radius: CGFloat, fill: NSColor, stroke: NSColor? = nil, lineWidth: CGFloat = 1) {
    let path = NSBezierPath(
        roundedRect: NSRect(x: x, y: CGFloat(H) - top - height, width: width, height: height),
        xRadius: radius,
        yRadius: radius
    )
    fill.setFill()
    path.fill()
    if let stroke {
        stroke.setStroke()
        path.lineWidth = lineWidth
        path.stroke()
    }
}

func drawText(_ string: String, x: CGFloat, top: CGFloat, font: NSFont, color: NSColor = ink, width: CGFloat? = nil, align: String = "left") {
    let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: color]
    let attributed = NSAttributedString(string: string, attributes: attributes)
    let size = attributed.size()
    var px = x
    if let width {
        if align == "right" {
            px = x + width - size.width
        } else if align == "center" {
            px = x + (width - size.width) / 2
        }
    }
    let py = CGFloat(H) - top - size.height
    attributed.draw(at: NSPoint(x: px, y: py))
}

func drawCentered(_ string: String, top: CGFloat, font: NSFont, color: NSColor = ink, left: CGFloat = 0, width: CGFloat = CGFloat(W)) {
    drawText(string, x: left, top: top, font: font, color: color, width: width, align: "center")
}

func drawRow(_ left: String, _ right: String, x: CGFloat, top: CGFloat, width: CGFloat, font: NSFont, color: NSColor = ink) {
    drawText(left, x: x, top: top, font: font, color: color)
    drawText(right, x: x, top: top, font: font, color: color, width: width, align: "right")
}

func rule(_ y: CGFloat, x: CGFloat, width: CGFloat, color: NSColor, thickness: CGFloat = 3) {
    fillTop(x, y, width, thickness, color)
}

func withTransform(centerTop: CGPoint, tiltDeg: CGFloat, _ body: () -> Void) {
    let cg = NSGraphicsContext.current!.cgContext
    cg.saveGState()
    let cx = centerTop.x
    let cy = CGFloat(H) - centerTop.y
    cg.translateBy(x: cx, y: cy)
    cg.rotate(by: tiltDeg * .pi / 180)
    cg.translateBy(x: -cx, y: -cy)
    body()
    cg.restoreGState()
}

func drawPaper(left: CGFloat, top: CGFloat, width: CGFloat, height: CGFloat, color: NSColor, tilt: CGFloat, creaseFraction: CGFloat, creaseSlope: CGFloat = 0.018, _ body: () -> Void) {
    withTransform(centerTop: CGPoint(x: left + width / 2, y: top + height / 2), tiltDeg: tilt) {
        for layer in (0..<8).reversed() {
            let step = CGFloat(8 - layer)
            let grow = step * 7
            let offset = step * 5
            let shadow = NSBezierPath(
                roundedRect: NSRect(
                    x: left + offset - grow * 0.3,
                    y: CGFloat(H) - top - height - offset - grow,
                    width: width + grow * 0.6,
                    height: height + grow * 0.6
                ),
                xRadius: 22,
                yRadius: 22
            )
            NSColor(white: 0, alpha: 0.032).setFill()
            shadow.fill()
        }
        let paper = NSBezierPath(
            roundedRect: NSRect(x: left, y: CGFloat(H) - top - height, width: width, height: height),
            xRadius: 8,
            yRadius: 8
        )
        color.setFill()
        paper.fill()
        NSColor(white: 1, alpha: 0.28).setStroke()
        paper.lineWidth = 2
        paper.stroke()

        body()

        let y1 = top + height * creaseFraction
        let y2 = y1 + width * creaseSlope
        let crease = NSBezierPath()
        crease.move(to: NSPoint(x: left + 18, y: CGFloat(H) - y1))
        crease.line(to: NSPoint(x: left + width - 18, y: CGFloat(H) - y2))
        crease.lineWidth = 8
        NSColor(white: 0, alpha: 0.055).setStroke()
        crease.stroke()

        let highlight = NSBezierPath()
        highlight.move(to: NSPoint(x: left + 18, y: CGFloat(H) - y1 + 4))
        highlight.line(to: NSPoint(x: left + width - 18, y: CGFloat(H) - y2 + 4))
        highlight.lineWidth = 3
        NSColor(white: 1, alpha: 0.16).setStroke()
        highlight.stroke()
    }
}

func drawFinderOnly(left: CGFloat, top: CGFloat, module: CGFloat) {
    let pattern: [[Int]] = [
        [1, 1, 1, 1, 1, 1, 1],
        [1, 0, 0, 0, 0, 0, 1],
        [1, 0, 1, 1, 1, 0, 1],
        [1, 0, 1, 1, 1, 0, 1],
        [1, 0, 1, 1, 1, 0, 1],
        [1, 0, 0, 0, 0, 0, 1],
        [1, 1, 1, 1, 1, 1, 1],
    ]
    let places: [(CGFloat, CGFloat)] = [(0, 0), (14, 0), (0, 14)]
    for (ox, oy) in places {
        for row in 0..<7 {
            for col in 0..<7 where pattern[row][col] == 1 {
                fillTop(left + (ox + CGFloat(col)) * module, top + (oy + CGFloat(row)) * module, module, module, rgb(0.03, 0.03, 0.04))
            }
        }
    }
}

func drawBarcode(left: CGFloat, top: CGFloat, width: CGFloat, height: CGFloat, seed: UInt64) {
    var rng = Seeded(seed)
    var x = left
    let dark = rgb(0.10, 0.10, 0.11)
    while x < left + width - 8 {
        let bar = 4 + CGFloat(rng.next() % 10)
        let wide = 4 + CGFloat(rng.next() % 10)
        if x + bar > left + width { break }
        fillTop(x, top, bar, height, dark)
        x += bar + wide
    }
}

func drawTableBackground(base: NSColor, light: NSColor, seed: UInt64) {
    fillTop(0, 0, CGFloat(W), CGFloat(H), base)
    var rng = Seeded(seed ^ 0x9e3779b97f4a7c15)
    for _ in 0..<130 {
        let y = rng.unit() * CGFloat(H)
        let thickness = 1.5 + rng.unit() * 5
        let shade = rng.unit() < 0.5
            ? NSColor(white: 1, alpha: 0.012 + rng.unit() * 0.025)
            : NSColor(white: 0, alpha: 0.012 + rng.unit() * 0.028)
        fillTop(0, y, CGFloat(W), thickness, shade)
    }
    let cg = NSGraphicsContext.current!.cgContext
    cg.saveGState()
    let space = CGColorSpaceCreateDeviceRGB()
    let colors = [light.cgColor, NSColor(white: 0, alpha: 0).cgColor] as CFArray
    let gradient = CGGradient(colorsSpace: space, colors: colors, locations: [0, 1])!
    cg.drawLinearGradient(
        gradient,
        start: CGPoint(x: 0, y: CGFloat(H)),
        end: CGPoint(x: CGFloat(W), y: 0),
        options: [.drawsBeforeStartLocation, .drawsAfterEndLocation]
    )
    cg.restoreGState()
}

func drawLighting(seed: UInt64, strength: CGFloat, fromLeft: Bool = true) {
    let cg = NSGraphicsContext.current!.cgContext
    let space = CGColorSpaceCreateDeviceRGB()
    cg.saveGState()
    let start = fromLeft ? CGPoint(x: 0, y: CGFloat(H)) : CGPoint(x: CGFloat(W), y: CGFloat(H))
    let end = fromLeft ? CGPoint(x: CGFloat(W), y: 0) : CGPoint(x: 0, y: 0)
    let colors = [
        NSColor(white: 1, alpha: 0.17 * strength).cgColor,
        NSColor(white: 1, alpha: 0.02 * strength).cgColor,
        NSColor(white: 0.05, alpha: 0.0).cgColor,
        NSColor(white: 0, alpha: 0.15 * strength).cgColor,
    ] as CFArray
    let gradient = CGGradient(colorsSpace: space, colors: colors, locations: [0.0, 0.32, 0.64, 1.0])!
    cg.drawLinearGradient(gradient, start: start, end: end, options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    cg.restoreGState()

    let center = CGPoint(x: CGFloat(W) * (fromLeft ? 0.43 : 0.57), y: CGFloat(H) * 0.57)
    let vignetteColors = [
        NSColor(white: 0, alpha: 0).cgColor,
        NSColor(white: 0, alpha: 0.10 * strength).cgColor,
    ] as CFArray
    let vignette = CGGradient(colorsSpace: space, colors: vignetteColors, locations: [0.56, 1.0])!
    cg.saveGState()
    cg.drawRadialGradient(
        vignette,
        startCenter: center,
        startRadius: 0,
        endCenter: CGPoint(x: CGFloat(W) / 2, y: CGFloat(H) / 2),
        endRadius: CGFloat(W) * 0.72,
        options: [.drawsBeforeStartLocation, .drawsAfterEndLocation]
    )
    cg.restoreGState()
}

func makeNoiseTile(seed: UInt64, size: Int = 384) -> NSImage {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: size,
        pixelsHigh: size,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    )!
    var rng = Seeded(seed ^ 0xa5a5a5a5a5a5a5a5)
    let data = rep.bitmapData!
    let stride = rep.bytesPerRow
    for y in 0..<size {
        for x in 0..<size {
            let value = UInt8(105 + (rng.next() % 60))
            let index = y * stride + x * 4
            data[index] = value
            data[index + 1] = value
            data[index + 2] = value
            data[index + 3] = 255
        }
    }
    let cg = rep.cgImage!
    return NSImage(cgImage: cg, size: NSSize(width: size, height: size))
}

func drawNoise(seed: UInt64, alpha: CGFloat = 0.075) {
    let tile = makeNoiseTile(seed: seed)
    let cg = NSGraphicsContext.current!.cgContext
    cg.saveGState()
    cg.setBlendMode(.softLight)
    cg.setAlpha(alpha)
    NSColor(patternImage: tile).setFill()
    NSRect(x: 0, y: 0, width: CGFloat(W), height: CGFloat(H)).fill()
    cg.restoreGState()
}

func drawSpecks(seed: UInt64, count: Int = 46) {
    var rng = Seeded(seed ^ 0x5deece66d)
    for _ in 0..<count {
        let x = rng.unit() * CGFloat(W)
        let top = rng.unit() * CGFloat(H)
        let size = 1.5 + pow(rng.unit(), 3) * 5.5
        let dark = rng.unit() < 0.68
        let alpha = 0.08 + rng.unit() * 0.12
        (dark ? NSColor(white: 0.08, alpha: alpha) : NSColor(white: 1, alpha: alpha)).setFill()
        NSBezierPath(ovalIn: NSRect(x: x, y: CGFloat(H) - top, width: size, height: size)).fill()
    }
}

func drawHardwareInvoice(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2360
    let height: CGFloat = 3500
    let paper = rgb(0.965, 0.972, 0.96)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: -1.15, creaseFraction: 0.84) {
        let x = left + 170
        let cw = width - 340
        let teal = rgb(0.06, 0.31, 0.35)
        fillTop(left + 150, top + 100, width - 300, 18, teal)
        drawCentered("DATU HARDWARE AND BUILDING SUPPLIES", top: top + 180, font: font("Helvetica Neue", 84, bold: true), color: teal, left: left + 80, width: width - 160)
        drawCentered("SALES INVOICE", top: top + 310, font: font("Helvetica Neue", 58, bold: true), left: left, width: width)
        drawCentered("Brgy. Mapayapa, Sample City", top: top + 405, font: font("Helvetica Neue", 42), color: mutedInk, left: left, width: width)
        rule(top + 485, x: left + 160, width: width - 320, color: teal, thickness: 5)
        drawRow("Invoice No. 2026-1103", "Date: 03 Nov 2026", x: x, top: top + 530, width: cw, font: font("Helvetica Neue", 44, bold: true))
        rule(top + 610, x: left + 160, width: width - 320, color: teal, thickness: 2)
        drawText("QTY", x: x, top: top + 665, font: font("Helvetica Neue", 40, bold: true), color: mutedInk)
        drawText("DESCRIPTION", x: x + 180, top: top + 665, font: font("Helvetica Neue", 40, bold: true), color: mutedInk)
        drawText("AMOUNT", x: x, top: top + 665, font: font("Helvetica Neue", 40, bold: true), color: mutedInk, width: cw, align: "right")

        let items: [(String, String, String)] = [
            ("2", "PVC Pipe 1/2 x 10ft", "290.00"),
            ("1", "Paint Brush 2in", "85.00"),
            ("1", "Concrete Nails 1kg", "120.00"),
            ("1", "Work Gloves 1 pair", "76.20"),
        ]
        for (index, item) in items.enumerated() {
            let y = top + 765 + CGFloat(index) * 150
            drawText(item.0, x: x, top: y, font: font("Helvetica Neue", 48))
            drawText(item.1, x: x + 180, top: y, font: font("Helvetica Neue", 48))
            drawText(item.2, x: x, top: y, font: font("Helvetica Neue", 48), width: cw, align: "right")
        }
        rule(top + 1400, x: left + 160, width: width - 320, color: teal, thickness: 3)
        drawRow("TOTAL", "PHP 571.20", x: x, top: top + 1480, width: cw, font: font("Helvetica Neue", 58, bold: true), color: teal)
        drawRow("CASH", "PHP 600.00", x: x, top: top + 1600, width: cw, font: font("Helvetica Neue", 48))
        drawRow("CHANGE", "PHP 28.80", x: x, top: top + 1695, width: cw, font: font("Helvetica Neue", 48))
        rule(top + 1810, x: left + 160, width: width - 320, color: teal, thickness: 2)

        let fieldFont = font("Helvetica Neue", 46)
        drawText("SC/PWD ID No.: ________________________", x: x, top: top + 1900, font: fieldFont)
        drawText("SC/PWD Name: __________________________", x: x, top: top + 2015, font: fieldFont)
        drawText("SC/PWD Signature: _____________________", x: x, top: top + 2130, font: fieldFont)
        drawText("SC/PWD Discount: ______________________", x: x, top: top + 2245, font: fieldFont)
        drawCentered("Thank you for shopping with us!", top: top + 2470, font: font("Helvetica Neue", 46, italic: true), color: mutedInk, left: left, width: width)
        drawCentered("This serves as your sales invoice.", top: top + 2560, font: font("Helvetica Neue", 38), color: mutedInk, left: left, width: width)
    }
}

func drawSupermarketThermal(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 1800
    let height: CGFloat = 3350
    let paper = rgb(0.975, 0.971, 0.955)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: 0.85, creaseFraction: 0.86) {
        let x = left + 130
        let cw = width - 260
        drawCentered("CASA BUENO SUPERMARKET", top: top + 170, font: font("Helvetica Neue", 62, bold: true), left: left, width: width)
        drawCentered("Brgy. Masaya, Sample City", top: top + 275, font: font("Helvetica Neue", 40), color: mutedInk, left: left, width: width)
        drawCentered("VAT REG TIN 000-123-456-000", top: top + 340, font: font("Helvetica Neue", 38), color: mutedInk, left: left, width: width)
        drawCentered("SALES INVOICE", top: top + 430, font: font("Helvetica Neue", 50, bold: true), left: left, width: width)
        drawCentered("Date: 04 Nov 2026  10:42 AM", top: top + 515, font: font("Helvetica Neue", 42), left: left, width: width)
        drawCentered("OR No. 11042", top: top + 585, font: font("Helvetica Neue", 42), left: left, width: width)
        rule(top + 665, x: x, width: cw, color: rgb(0.35, 0.35, 0.35), thickness: 3)
        let items: [(String, String)] = [
            ("Rice 5kg", "275.00"),
            ("Fresh Milk 1L", "95.00"),
            ("Eggs 12pcs", "120.00"),
            ("Laundry Soap", "60.00"),
        ]
        for (index, item) in items.enumerated() {
            drawRow(item.0, item.1, x: x, top: top + 735 + CGFloat(index) * 135, width: cw, font: font("Helvetica Neue", 48))
        }
        rule(top + 1320, x: x, width: cw, color: rgb(0.35, 0.35, 0.35), thickness: 3)
        drawRow("VATable Sales", "491.07", x: x, top: top + 1390, width: cw, font: font("Helvetica Neue", 44))
        drawRow("VAT (12%)", "58.93", x: x, top: top + 1475, width: cw, font: font("Helvetica Neue", 44))
        rule(top + 1560, x: x, width: cw, color: rgb(0.20, 0.20, 0.20), thickness: 4)
        drawRow("TOTAL", "PHP 550.00", x: x, top: top + 1630, width: cw, font: font("Helvetica Neue", 68, bold: true))
        drawRow("CASH", "PHP 600.00", x: x, top: top + 1745, width: cw, font: font("Helvetica Neue", 48))
        drawRow("CHANGE", "PHP 50.00", x: x, top: top + 1840, width: cw, font: font("Helvetica Neue", 48))
        rule(top + 1930, x: x, width: cw, color: rgb(0.35, 0.35, 0.35), thickness: 3)
        drawCentered("THANK YOU FOR SHOPPING", top: top + 2010, font: font("Helvetica Neue", 44, bold: true), left: left, width: width)
        drawCentered("This serves as your invoice.", top: top + 2090, font: font("Helvetica Neue", 38), left: left, width: width)
        drawCentered("Keep your receipt.", top: top + 2160, font: font("Helvetica Neue", 38), left: left, width: width)
        drawBarcode(left: left + 420, top: top + 2410, width: 960, height: 190, seed: 20261104)
        drawCentered("20261104", top: top + 2630, font: font("Helvetica Neue", 40, bold: true), color: rgb(0.10, 0.10, 0.11), left: left, width: width)
    }
}

func drawRestaurant(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2400
    let height: CGFloat = 3400
    let paper = rgb(0.978, 0.955, 0.905)
    let maroon = rgb(0.34, 0.10, 0.08)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: 1.35, creaseFraction: 0.78) {
        let x = left + 190
        let cw = width - 380
        drawCentered("SAMPAGUITA KITCHEN AND GRILL", top: top + 170, font: font("Georgia", 76, bold: true), color: maroon, left: left + 60, width: width - 120)
        drawCentered("Brgy. Mapayapa, Sample City", top: top + 290, font: font("Helvetica Neue", 42), color: mutedInk, left: left, width: width)
        drawCentered("OFFICIAL RECEIPT", top: top + 380, font: font("Helvetica Neue", 54, bold: true), left: left, width: width)
        rule(top + 460, x: x, width: cw, color: maroon, thickness: 5)
        drawRow("OR No. 2047", "Date: 07 Nov 2026", x: x, top: top + 515, width: cw, font: font("Menlo", 44, bold: true))
        drawRow("Table 5", "Guests: 2", x: x, top: top + 595, width: cw, font: font("Helvetica Neue", 42))
        rule(top + 675, x: x, width: cw, color: maroon, thickness: 2)
        let items: [(String, String)] = [
            ("Sinigang na Hipon", "420.00"),
            ("Lechon Kawali", "380.00"),
            ("Garlic Rice x3", "120.00"),
            ("Halo-Halo x2", "250.00"),
        ]
        for (index, item) in items.enumerated() {
            drawRow(item.0, item.1, x: x, top: top + 745 + CGFloat(index) * 140, width: cw, font: font("Helvetica Neue", 50))
        }
        rule(top + 1325, x: x, width: cw, color: maroon, thickness: 2)
        let breakdown: [(String, String)] = [
            ("GROSS SALES", "1,170.00"),
            ("SENIOR CITIZEN DISCOUNT (20%)", "-234.00"),
            ("NET SALES", "936.00"),
            ("SERVICE CHARGE (10%)", "93.60"),
        ]
        for (index, line) in breakdown.enumerated() {
            drawRow(line.0, line.1, x: x, top: top + 1385 + CGFloat(index) * 86, width: cw, font: font("Helvetica Neue", 44))
        }
        rule(top + 1740, x: x, width: cw, color: maroon, thickness: 3)
        drawRow("TOTAL DUE", "PHP 1,029.60", x: x, top: top + 1805, width: cw, font: font("Helvetica Neue", 64, bold: true), color: maroon)
        drawRow("CASH", "PHP 1,100.00", x: x, top: top + 1920, width: cw, font: font("Helvetica Neue", 50))
        drawRow("CHANGE", "PHP 70.40", x: x, top: top + 2005, width: cw, font: font("Helvetica Neue", 50))
        rule(top + 2090, x: x, width: cw, color: maroon, thickness: 2)
        drawCentered("Salamat po!", top: top + 2160, font: font("Georgia", 54, italic: true), color: maroon, left: left, width: width)
        drawCentered("Please come again.", top: top + 2255, font: font("Helvetica Neue", 42), color: mutedInk, left: left, width: width)
    }
}

func drawPharmacy(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2300
    let height: CGFloat = 3550
    let paper = rgb(0.968, 0.979, 0.972)
    let teal = rgb(0.04, 0.34, 0.30)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: -1.55, creaseFraction: 0.77) {
        let x = left + 180
        let cw = width - 360
        fillTop(left + 160, top + 105, width - 320, 18, teal)
        drawCentered("STELLA MARIS PHARMACY", top: top + 185, font: font("Helvetica Neue", 82, bold: true), color: teal, left: left, width: width)
        drawCentered("Brgy. Masaya, Sample City", top: top + 300, font: font("Helvetica Neue", 40), color: mutedInk, left: left, width: width)
        drawCentered("SALES RECEIPT", top: top + 390, font: font("Helvetica Neue", 56, bold: true), left: left, width: width)
        drawRow("Receipt No. 30921", "Date: 09 Nov 2026", x: x, top: top + 505, width: cw, font: font("Menlo", 44))
        rule(top + 585, x: x, width: cw, color: teal, thickness: 4)
        let items: [(String, String)] = [
            ("Paracetamol 500mg x10", "65.00"),
            ("Cough Syrup 120ml", "145.00"),
            ("Vitamin C 500mg x10", "80.00"),
            ("Face Mask x5", "29.20"),
        ]
        for (index, item) in items.enumerated() {
            drawRow(item.0, item.1, x: x, top: top + 660 + CGFloat(index) * 140, width: cw, font: font("Helvetica Neue", 50))
        }
        rule(top + 1250, x: x, width: cw, color: teal, thickness: 2)
        drawRow("TOTAL", "₱319.20", x: x, top: top + 1320, width: cw, font: font("Helvetica Neue", 64, bold: true), color: teal)
        drawRow("CASH", "₱500.00", x: x, top: top + 1435, width: cw, font: font("Helvetica Neue", 50))
        drawRow("CHANGE", "₱180.80", x: x, top: top + 1520, width: cw, font: font("Helvetica Neue", 50))
        rule(top + 1610, x: x, width: cw, color: teal, thickness: 2)
        drawCentered("Thank you! Get well soon.", top: top + 1685, font: font("Helvetica Neue", 44, italic: true), color: mutedInk, left: left, width: width)
        let module: CGFloat = 20
        let side = 21 * module
        drawFinderOnly(left: left + (width - side) / 2, top: top + 1950, module: module)
        drawCentered("Scan to verify receipt", top: top + 2440, font: font("Helvetica Neue", 34), color: mutedInk, left: left, width: width)
        drawCentered("Keep this receipt for your records.", top: top + 2580, font: font("Helvetica Neue", 36), color: mutedInk, left: left, width: width)
    }
}

func drawFuel(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2400
    let height: CGFloat = 3500
    let paper = rgb(0.972, 0.967, 0.94)
    let navy = rgb(0.07, 0.17, 0.34)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: 1.9, creaseFraction: 0.85) {
        let x = left + 180
        let cw = width - 360
        fillTop(left + 150, top + 105, width - 300, 20, navy)
        fillTop(left + 150, top + 135, width - 300, 8, rgb(0.72, 0.16, 0.10))
        drawCentered("ALON POLARIS FUEL STATION", top: top + 185, font: font("Helvetica Neue", 80, bold: true), color: navy, left: left, width: width)
        drawCentered("Brgy. Masaya, Sample City", top: top + 305, font: font("Helvetica Neue", 40), color: mutedInk, left: left, width: width)
        drawCentered("SALES RECEIPT", top: top + 395, font: font("Helvetica Neue", 56, bold: true), left: left, width: width)
        drawRow("Pump 03", "Date: 11 Nov 2026", x: x, top: top + 505, width: cw, font: font("Menlo", 46))
        rule(top + 590, x: x, width: cw, color: navy, thickness: 4)
        drawRow("Diesel", "25.00 L", x: x, top: top + 665, width: cw, font: font("Helvetica Neue", 52))
        drawRow("Price/Liter", "PHP 29.00/L", x: x, top: top + 765, width: cw, font: font("Helvetica Neue", 52))
        rule(top + 855, x: x, width: cw, color: navy, thickness: 2)
        drawRow("TOTAL", "PHP 725.00", x: x, top: top + 925, width: cw, font: font("Helvetica Neue", 66, bold: true), color: navy)
        drawRow("CASH", "PHP 1,000.00", x: x, top: top + 1045, width: cw, font: font("Helvetica Neue", 50))
        drawRow("CHANGE", "PHP 275.00", x: x, top: top + 1130, width: cw, font: font("Helvetica Neue", 50))
        rule(top + 1220, x: x, width: cw, color: navy, thickness: 2)
        drawCentered("Thank you for fueling with us!", top: top + 1295, font: font("Helvetica Neue", 44, italic: true), color: mutedInk, left: left, width: width)
        let module: CGFloat = 20
        drawFinderOnly(left: left + width - 700, top: top + 2050, module: module)
        drawCentered("Scan to verify your fuel receipt", top: top + 2540, font: font("Helvetica Neue", 34), color: mutedInk, left: left, width: width)
        drawCentered("Drive safely. Salamat po!", top: top + 2690, font: font("Helvetica Neue", 42), color: mutedInk, left: left, width: width)
    }
}

func drawOfficialHandwritten(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2280
    let height: CGFloat = 3640
    let paper = rgb(0.978, 0.958, 0.895)
    let navy = rgb(0.10, 0.18, 0.36)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: -1.05, creaseFraction: 0.70) {
        let l = left + 210
        let r = left + width - 210
        let cw = r - l
        roundedTop(left + 95, top + 95, width - 190, height - 190, radius: 6, fill: paper, stroke: navy, lineWidth: 4)
        roundedTop(left + 118, top + 118, width - 236, height - 236, radius: 4, fill: paper, stroke: navy, lineWidth: 2)
        drawCentered("BAYANIHAN PRINTING AND SIGNS", top: top + 210, font: font("Georgia", 72, bold: true), color: navy, left: left + 80, width: width - 160)
        drawCentered("Brgy. Mapayapa, Sample City", top: top + 315, font: font("Helvetica Neue", 38), color: mutedInk, left: left, width: width)
        drawCentered("OFFICIAL RECEIPT", top: top + 400, font: font("Georgia", 58, bold: true), color: navy, left: left, width: width)
        drawRow("No. 004512", "Date: 13 Nov 2026", x: l, top: top + 500, width: cw, font: font("Menlo", 44, bold: true))
        rule(top + 585, x: l, width: cw, color: navy, thickness: 3)
        drawText("Received from: Invented Customer", x: l, top: top + 650, font: font("Helvetica Neue", 48))
        drawText("For: Tarpaulin printing 4x6 ft", x: l, top: top + 740, font: font("Helvetica Neue", 48))

        let boxLeft = left + 470
        let boxTop = top + 930
        let boxWidth: CGFloat = 1340
        let boxHeight: CGFloat = 380
        drawText("TOTAL AMOUNT", x: boxLeft, top: top + 850, font: font("Helvetica Neue", 44, bold: true), color: navy)
        roundedTop(boxLeft, boxTop, boxWidth, boxHeight, radius: 10, fill: rgb(0.992, 0.982, 0.935), stroke: navy, lineWidth: 5)
        withTransform(centerTop: CGPoint(x: boxLeft + boxWidth / 2, y: boxTop + boxHeight / 2), tiltDeg: -3.0) {
            let handwriting = font("Bradley Hand", 148, bold: true)
            drawCentered("₱2,350.00", top: boxTop + 96, font: handwriting, color: rgb(0.05, 0.12, 0.38), left: boxLeft + 30, width: boxWidth - 60)
        }
        drawText("Amount in words: Two thousand three hundred fifty pesos only", x: l, top: top + 1390, font: font("Helvetica Neue", 40, italic: true), color: rgb(0.20, 0.20, 0.24))
        drawText("Payment method: Cash", x: l, top: top + 1475, font: font("Helvetica Neue", 40), color: rgb(0.20, 0.20, 0.24))
        rule(top + 1580, x: l, width: cw, color: navy, thickness: 2)
        drawCentered("Thank you for your business!", top: top + 1680, font: font("Georgia", 48, italic: true), color: navy, left: left, width: width)
        drawCentered("Please keep this receipt.", top: top + 1775, font: font("Helvetica Neue", 38), color: mutedInk, left: left, width: width)
        drawCentered("004512", top: top + 1905, font: font("Helvetica Neue", 44, bold: true), color: navy, left: left, width: width)
    }
}

func drawElectricBill(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2400
    let height: CGFloat = 3550
    let paper = rgb(0.955, 0.976, 0.986)
    let blue = rgb(0.05, 0.24, 0.46)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: 0.95, creaseFraction: 0.78) {
        let x = left + 190
        let cw = width - 380
        fillTop(left + 150, top + 105, width - 300, 22, blue)
        fillTop(left + 150, top + 137, width - 300, 8, rgb(0.88, 0.48, 0.08))
        drawCentered("BAYANIHAN ELECTRIC COOPERATIVE", top: top + 190, font: font("Helvetica Neue", 76, bold: true), color: blue, left: left, width: width)
        drawCentered("Brgy. Mapayapa, Sample City", top: top + 300, font: font("Helvetica Neue", 40), color: mutedInk, left: left, width: width)
        drawCentered("ELECTRIC BILL", top: top + 390, font: font("Helvetica Neue", 58, bold: true), left: left, width: width)
        drawText("Account No. 0000-1122-3344", x: x, top: top + 495, font: font("Menlo", 44), color: mutedInk)
        drawText("Billing Date: 05 Nov 2026", x: x, top: top + 575, font: font("Menlo", 46, bold: true))
        drawText("Due Date: 25 Nov 2026", x: x, top: top + 655, font: font("Menlo", 46, bold: true))
        rule(top + 735, x: x, width: cw, color: blue, thickness: 4)
        drawRow("Previous Balance", "PHP 500.00", x: x, top: top + 815, width: cw, font: font("Helvetica Neue", 52))
        drawRow("Current Charges", "PHP 2,345.00", x: x, top: top + 910, width: cw, font: font("Helvetica Neue", 52))
        rule(top + 1005, x: x, width: cw, color: blue, thickness: 2)
        drawRow("TOTAL AMOUNT DUE", "PHP 2,845.00", x: x, top: top + 1075, width: cw, font: font("Helvetica Neue", 64, bold: true), color: blue)
        drawText("Please pay on or before 25 Nov 2026.", x: x, top: top + 1190, font: font("Helvetica Neue", 42), color: mutedInk)
        let module: CGFloat = 20
        let side = 21 * module
        drawFinderOnly(left: left + (width - side) / 2, top: top + 1550, module: module)
        drawCentered("Scan to pay or verify", top: top + 2040, font: font("Helvetica Neue", 34), color: mutedInk, left: left, width: width)
        drawCentered("Thank you for paying on time.", top: top + 2320, font: font("Helvetica Neue", 42), color: mutedInk, left: left, width: width)
    }
}

func drawWaterBill(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2380
    let height: CGFloat = 3520
    let paper = rgb(0.962, 0.986, 0.978)
    let blue = rgb(0.04, 0.32, 0.52)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: -1.4, creaseFraction: 0.78) {
        let x = left + 190
        let cw = width - 380
        fillTop(left + 150, top + 105, width - 300, 22, blue)
        fillTop(left + 150, top + 137, width - 300, 8, rgb(0.08, 0.60, 0.60))
        drawCentered("TAGUMPAY WATER DISTRICT", top: top + 190, font: font("Helvetica Neue", 80, bold: true), color: blue, left: left, width: width)
        drawCentered("Brgy. Masaya, Sample City", top: top + 300, font: font("Helvetica Neue", 40), color: mutedInk, left: left, width: width)
        drawCentered("WATER BILL", top: top + 390, font: font("Helvetica Neue", 58, bold: true), left: left, width: width)
        drawText("Account No. 7788-4455", x: x, top: top + 495, font: font("Menlo", 44), color: mutedInk)
        drawText("Billing Date: 06 Nov 2026", x: x, top: top + 575, font: font("Menlo", 46, bold: true))
        drawText("Due Date: 28 Nov 2026", x: x, top: top + 655, font: font("Menlo", 46, bold: true))
        rule(top + 735, x: x, width: cw, color: blue, thickness: 4)
        drawRow("Previous Balance", "PHP 120.00", x: x, top: top + 815, width: cw, font: font("Helvetica Neue", 52))
        drawRow("Current Charges", "PHP 565.50", x: x, top: top + 910, width: cw, font: font("Helvetica Neue", 52))
        rule(top + 1005, x: x, width: cw, color: blue, thickness: 2)
        drawRow("TOTAL AMOUNT DUE", "PHP 685.50", x: x, top: top + 1075, width: cw, font: font("Helvetica Neue", 64, bold: true), color: blue)
        drawText("Please pay on or before 28 Nov 2026.", x: x, top: top + 1190, font: font("Helvetica Neue", 42), color: mutedInk)
        let module: CGFloat = 20
        let side = 21 * module
        drawFinderOnly(left: left + (width - side) / 2, top: top + 1550, module: module)
        drawCentered("Scan to pay or verify", top: top + 2040, font: font("Helvetica Neue", 34), color: mutedInk, left: left, width: width)
        drawCentered("Thank you for conserving water.", top: top + 2320, font: font("Helvetica Neue", 42), color: mutedInk, left: left, width: width)
    }
}

func drawBayanWallet() {
    let cg = NSGraphicsContext.current!.cgContext
    let space = CGColorSpaceCreateDeviceRGB()
    cg.saveGState()
    let gradient = CGGradient(
        colorsSpace: space,
        colors: [rgb(0.05, 0.27, 0.58).cgColor, rgb(0.02, 0.52, 0.53).cgColor] as CFArray,
        locations: [0.0, 1.0]
    )!
    cg.drawLinearGradient(gradient, start: CGPoint(x: 0, y: CGFloat(H)), end: CGPoint(x: CGFloat(W), y: 0), options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    cg.restoreGState()

    withTransform(centerTop: CGPoint(x: CGFloat(W) / 2, y: CGFloat(H) / 2), tiltDeg: 0.75) {
        drawText("9:41", x: 180, top: 85, font: font("Helvetica Neue", 54, bold: true), color: .white)
        for index in 0..<4 {
            fillTop(CGFloat(W - 330 + index * 24), 82 + CGFloat(3 - index) * 9, 14, 38 - CGFloat(3 - index) * 9, NSColor(white: 1, alpha: 0.92))
        }
        roundedTop(CGFloat(W - 235), 82, 52, 44, radius: 10, fill: .clear, stroke: NSColor(white: 1, alpha: 0.92), lineWidth: 5)
        fillTop(CGFloat(W - 226), 90, 30, 28, NSColor(white: 1, alpha: 0.92))
        drawCentered("BayanWallet", top: 165, font: font("Helvetica Neue", 78, bold: true), color: .white)
        drawCentered("PAYMENT RECEIPT", top: 270, font: font("Helvetica Neue", 40, bold: true), color: NSColor(white: 1, alpha: 0.9))

        let cardLeft: CGFloat = 250
        let cardTop: CGFloat = 350
        let cardWidth: CGFloat = 2500
        let cardHeight: CGFloat = 3000
        for layer in (0..<7).reversed() {
            let step = CGFloat(7 - layer)
            let grow = step * 6
            let offset = step * 4
            let shadow = NSBezierPath(
                roundedRect: NSRect(x: cardLeft + offset - grow * 0.3, y: CGFloat(H) - cardTop - cardHeight - offset - grow, width: cardWidth + grow * 0.6, height: cardHeight + grow * 0.6),
                xRadius: 82,
                yRadius: 82
            )
            NSColor(white: 0, alpha: 0.035).setFill()
            shadow.fill()
        }
        roundedTop(cardLeft, cardTop, cardWidth, cardHeight, radius: 78, fill: rgb(0.985, 0.992, 0.995))

        let green = rgb(0.04, 0.53, 0.40)
        let circleTop: CGFloat = 555
        let radius: CGFloat = 150
        let circle = NSBezierPath(
            ovalIn: NSRect(x: CGFloat(W) / 2 - radius, y: CGFloat(H) - circleTop - radius, width: radius * 2, height: radius * 2)
        )
        green.setFill()
        circle.fill()
        let check = NSBezierPath()
        check.move(to: NSPoint(x: CGFloat(W) / 2 - 72, y: CGFloat(H) - (circleTop + 5)))
        check.line(to: NSPoint(x: CGFloat(W) / 2 - 18, y: CGFloat(H) - (circleTop + 60)))
        check.line(to: NSPoint(x: CGFloat(W) / 2 + 82, y: CGFloat(H) - (circleTop - 52)))
        check.lineWidth = 28
        check.lineCapStyle = .round
        check.lineJoinStyle = .round
        NSColor.white.setStroke()
        check.stroke()

        drawCentered("Payment Sent", top: 820, font: font("Helvetica Neue", 68, bold: true), color: rgb(0.03, 0.38, 0.31), left: cardLeft, width: cardWidth)
        drawCentered("You sent", top: 965, font: font("Helvetica Neue", 48), color: mutedInk, left: cardLeft, width: cardWidth)
        drawCentered("PHP 1,250.00", top: 1040, font: font("Helvetica Neue", 108, bold: true), color: ink, left: cardLeft + 60, width: cardWidth - 120)
        drawCentered("To: Marisol Hardware", top: 1210, font: font("Helvetica Neue", 64, bold: true), color: ink, left: cardLeft + 60, width: cardWidth - 120)
        rule(1390, x: cardLeft + 160, width: cardWidth - 320, color: rgb(0.84, 0.88, 0.90), thickness: 3)
        drawCentered("From: Savings Wallet", top: 1470, font: font("Helvetica Neue", 46), color: mutedInk, left: cardLeft, width: cardWidth)
        drawCentered("Date: 15 Nov 2026 02:35 PM", top: 1565, font: font("Helvetica Neue", 46), color: ink, left: cardLeft, width: cardWidth)
        drawCentered("Reference No. 778899123", top: 1660, font: font("Helvetica Neue", 48, bold: true), color: ink, left: cardLeft, width: cardWidth)
        drawCentered("Status: Successful", top: 1760, font: font("Helvetica Neue", 48, bold: true), color: green, left: cardLeft, width: cardWidth)
        drawCentered("Thank you for using BayanWallet", top: 1950, font: font("Helvetica Neue", 42, italic: true), color: mutedInk, left: cardLeft, width: cardWidth)
    }

    let sheen = NSBezierPath()
    sheen.move(to: NSPoint(x: 120, y: CGFloat(H) - 250))
    sheen.line(to: NSPoint(x: 1220, y: CGFloat(H) - 2000))
    sheen.lineWidth = 150
    sheen.lineCapStyle = .round
    NSColor(white: 1, alpha: 0.045).setStroke()
    sheen.stroke()

    let scratch = NSBezierPath()
    scratch.move(to: NSPoint(x: 2350, y: CGFloat(H) - 650))
    scratch.line(to: NSPoint(x: 1750, y: CGFloat(H) - 2250))
    scratch.lineWidth = 4
    NSColor(white: 1, alpha: 0.12).setStroke()
    scratch.stroke()
}

func drawCafeSlip(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2240
    let height: CGFloat = 3250
    let paper = rgb(0.978, 0.957, 0.905)
    let brown = rgb(0.36, 0.19, 0.08)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: 1.65, creaseFraction: 0.76) {
        let x = left + 180
        let cw = width - 360
        drawCentered("Kapehan ni Maria", top: top + 170, font: font("Georgia", 86, bold: true), color: brown, left: left, width: width)
        drawCentered("Brgy. Mapayapa, Sample City", top: top + 300, font: font("Helvetica Neue", 40), color: mutedInk, left: left, width: width)
        drawCentered("RECEIPT", top: top + 385, font: font("Helvetica Neue", 54, bold: true), left: left, width: width)
        drawRow("Receipt No. 0198", "Date: 17 Nov 2026", x: x, top: top + 485, width: cw, font: font("Menlo", 44))
        rule(top + 565, x: x, width: cw, color: brown, thickness: 4)
        let items: [(String, String)] = [
            ("Kapeng Barako", "85.00"),
            ("Pandesal x2", "40.00"),
            ("Halo-Halo", "115.00"),
        ]
        for (index, item) in items.enumerated() {
            drawRow(item.0, item.1, x: x, top: top + 640 + CGFloat(index) * 140, width: cw, font: font("Helvetica Neue", 50))
        }
        rule(top + 1110, x: x, width: cw, color: brown, thickness: 2)
        drawRow("TOTAL", "₱240.00", x: x, top: top + 1180, width: cw, font: font("Helvetica Neue", 66, bold: true), color: brown)
        drawRow("CASH", "₱300.00", x: x, top: top + 1295, width: cw, font: font("Helvetica Neue", 50))
        drawRow("CHANGE", "₱60.00", x: x, top: top + 1380, width: cw, font: font("Helvetica Neue", 50))
        rule(top + 1465, x: x, width: cw, color: brown, thickness: 2)

        let boxLeft = left + 320
        let boxWidth = width - 640
        roundedTop(boxLeft, top + 1540, boxWidth, 380, radius: 22, fill: rgb(0.992, 0.982, 0.95), stroke: rgb(0.55, 0.38, 0.23), lineWidth: 3)
        drawCentered("Free Wi-Fi", top: top + 1580, font: font("Helvetica Neue", 44, bold: true), color: brown, left: boxLeft, width: boxWidth)
        drawCentered("Wi-Fi Network: KapehanGuest", top: top + 1665, font: font("Menlo", 44), color: ink, left: boxLeft, width: boxWidth)
        drawCentered("Wi-Fi Password: Kapehan2026", top: top + 1750, font: font("Menlo", 44), color: ink, left: boxLeft, width: boxWidth)
        drawCentered("Salamat po! Balik kayo.", top: top + 2050, font: font("Georgia", 50, italic: true), color: brown, left: left, width: width)
    }
}

func drawCarinderiaSlip(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2340
    let height: CGFloat = 3320
    let paper = rgb(0.982, 0.97, 0.93)
    let red = rgb(0.56, 0.14, 0.07)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: -1.75, creaseFraction: 0.64) {
        let x = left + 180
        let cw = width - 360
        fillTop(left + 150, top + 105, width - 300, 20, red)
        fillTop(left + 150, top + 135, width - 300, 8, rgb(0.88, 0.55, 0.10))
        drawCentered("MANG BINO'S CARINDERIA", top: top + 185, font: font("Helvetica Neue", 84, bold: true), color: red, left: left, width: width)
        drawCentered("Brgy. Mapayapa, Quezon City, Philippines", top: top + 310, font: font("Helvetica Neue", 42), color: mutedInk, left: left, width: width)
        drawCentered("SALES RECEIPT", top: top + 400, font: font("Helvetica Neue", 54, bold: true), left: left, width: width)
        drawRow("Receipt No. 0042", "Date: 19 Nov 2026", x: x, top: top + 505, width: cw, font: font("Menlo", 44))
        rule(top + 585, x: x, width: cw, color: red, thickness: 4)
        let items: [(String, String)] = [
            ("Adobo Rice", "95.00"),
            ("Sinigang Bowl", "65.00"),
            ("Sago't Gulaman", "40.00"),
        ]
        for (index, item) in items.enumerated() {
            drawRow(item.0, item.1, x: x, top: top + 660 + CGFloat(index) * 140, width: cw, font: font("Helvetica Neue", 50))
        }
        rule(top + 1120, x: x, width: cw, color: red, thickness: 2)
        drawRow("TOTAL", "P 200.00", x: x, top: top + 1190, width: cw, font: font("Helvetica Neue", 66, bold: true), color: red)
        drawRow("CASH", "P 200.00", x: x, top: top + 1305, width: cw, font: font("Helvetica Neue", 50))
        rule(top + 1395, x: x, width: cw, color: red, thickness: 2)
        drawCentered("Salamat po! Masarap at mura.", top: top + 1465, font: font("Georgia", 50, italic: true), color: red, left: left, width: width)
        drawCentered("Please come again.", top: top + 1560, font: font("Helvetica Neue", 42), color: mutedInk, left: left, width: width)
    }
}

func drawLaundrySlip(left: CGFloat, top: CGFloat) {
    let width: CGFloat = 2300
    let height: CGFloat = 3320
    let paper = rgb(0.958, 0.977, 0.992)
    let blue = rgb(0.06, 0.29, 0.49)
    drawPaper(left: left, top: top, width: width, height: height, color: paper, tilt: 1.25, creaseFraction: 0.64) {
        let x = left + 180
        let cw = width - 360
        fillTop(left + 150, top + 105, width - 300, 20, blue)
        drawCentered("ALING NENA'S LAUNDRY SHOP", top: top + 190, font: font("Helvetica Neue", 80, bold: true), color: blue, left: left, width: width)
        drawCentered("Quezon City", top: top + 310, font: font("Helvetica Neue", 44), color: mutedInk, left: left, width: width)
        drawCentered("LAUNDRY SLIP", top: top + 400, font: font("Helvetica Neue", 54, bold: true), left: left, width: width)
        drawRow("Slip No. 771", "Date: 22 Nov 2026", x: x, top: top + 505, width: cw, font: font("Menlo", 44))
        rule(top + 585, x: x, width: cw, color: blue, thickness: 4)
        let items: [(String, String)] = [
            ("Wash and Fold 5kg", "150.00"),
            ("Detergent", "45.00"),
        ]
        for (index, item) in items.enumerated() {
            drawRow(item.0, item.1, x: x, top: top + 665 + CGFloat(index) * 140, width: cw, font: font("Helvetica Neue", 50))
        }
        rule(top + 975, x: x, width: cw, color: blue, thickness: 2)
        drawRow("TOTAL", "195.00", x: x, top: top + 1045, width: cw, font: font("Helvetica Neue", 66, bold: true), color: blue)
        drawRow("CASH", "200.00", x: x, top: top + 1160, width: cw, font: font("Helvetica Neue", 50))
        drawRow("CHANGE", "5.00", x: x, top: top + 1245, width: cw, font: font("Helvetica Neue", 50))
        rule(top + 1335, x: x, width: cw, color: blue, thickness: 2)
        drawCentered("Thank you for your laundry!", top: top + 1410, font: font("Georgia", 50, italic: true), color: blue, left: left, width: width)
        drawCentered("Ready for pickup today.", top: top + 1510, font: font("Helvetica Neue", 42), color: mutedInk, left: left, width: width)
    }
}

struct PhotoSpec {
    let file: String
    let seed: UInt64
    let kind: String
    let exifDate: String
    let desktop: NSColor
    let lightColor: NSColor
    let strength: CGFloat
    let fromLeft: Bool
    let noiseAlpha: CGFloat
    let render: () -> Void
}

func makePhoto(_ spec: PhotoSpec) -> NSBitmapImageRep {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: displayW,
        pixelsHigh: displayH,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    )!
    // Draw with the 3000x4000 coordinates above into an 1800x2400 bitmap so
    // glyphs are rasterized at the final resolution rather than downscaled.
    rep.size = NSSize(width: W, height: H)
    let context = NSGraphicsContext(bitmapImageRep: rep)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = context
    context.cgContext.setShouldAntialias(true)
    context.imageInterpolation = .high

    if spec.kind == "wallet" {
        fillTop(0, 0, CGFloat(W), CGFloat(H), rgb(0.03, 0.34, 0.55))
    } else {
        drawTableBackground(base: spec.desktop, light: spec.lightColor, seed: spec.seed)
    }
    spec.render()
    drawLighting(seed: spec.seed, strength: spec.strength, fromLeft: spec.fromLeft)
    drawNoise(seed: spec.seed, alpha: spec.noiseAlpha)
    drawSpecks(seed: spec.seed, count: spec.kind == "wallet" ? 28 : 46)

    NSGraphicsContext.restoreGraphicsState()
    return rep
}

func storedLandscape(from upright: NSBitmapImageRep) -> CGImage {
    let source = upright.cgImage!
    let space = CGColorSpaceCreateDeviceRGB()
    let ctx = CGContext(
        data: nil,
        width: storedW,
        height: storedH,
        bitsPerComponent: 8,
        bytesPerRow: 0,
        space: space,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
    )!
    ctx.interpolationQuality = .none
    // The upright picture is drawn natively at 1800x2400. Rotate it 90
    // degrees counter-clockwise into a 2400x1800 raster; EXIF Orientation 6
    // turns it upright.
    ctx.concatenate(CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: CGFloat(storedW), ty: 0))
    ctx.draw(source, in: CGRect(x: 0, y: 0, width: displayW, height: displayH))
    return ctx.makeImage()!
}

func writeJPEG(_ image: CGImage, to url: URL, spec: PhotoSpec) throws {
    guard let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.jpeg.identifier as CFString, 1, nil) else {
        throw NSError(domain: "draw_receipt_photos", code: 1, userInfo: [NSLocalizedDescriptionKey: "could not create JPEG destination"])
    }
    let exif: [CFString: Any] = [
        kCGImagePropertyExifDateTimeOriginal: spec.exifDate,
        kCGImagePropertyExifDateTimeDigitized: spec.exifDate,
        kCGImagePropertyExifLensModel: "Invented Phone Lens",
        kCGImagePropertyExifFNumber: 1.8,
        kCGImagePropertyExifFocalLength: 24,
    ]
    let tiff: [CFString: Any] = [
        kCGImagePropertyTIFFOrientation: 6,
        kCGImagePropertyTIFFDateTime: spec.exifDate,
        kCGImagePropertyTIFFMake: "Invented",
        kCGImagePropertyTIFFModel: "Sample Phone",
    ]
    let properties: [CFString: Any] = [
        kCGImageDestinationLossyCompressionQuality: 0.28,
        kCGImagePropertyOrientation: 6,
        kCGImagePropertyExifDictionary: exif,
        kCGImagePropertyTIFFDictionary: tiff,
    ]
    CGImageDestinationAddImage(destination, image, properties as CFDictionary)
    guard CGImageDestinationFinalize(destination) else {
        throw NSError(domain: "draw_receipt_photos", code: 2, userInfo: [NSLocalizedDescriptionKey: "could not write JPEG"])
    }
}

let specs: [PhotoSpec] = [
    PhotoSpec(
        file: "01-hardware-sales-invoice.jpg", seed: 1103, kind: "paper", exifDate: "2026:12:20 09:05:00",
        desktop: rgb(0.35, 0.37, 0.39), lightColor: rgb(1.0, 0.94, 0.82, 0.16), strength: 1.0, fromLeft: true, noiseAlpha: 0.075,
        render: { drawHardwareInvoice(left: 320, top: 230) }
    ),
    PhotoSpec(
        file: "02-supermarket-thermal-vat.jpg", seed: 1104, kind: "paper", exifDate: "2026:12:20 09:11:00",
        desktop: rgb(0.52, 0.41, 0.31), lightColor: rgb(1.0, 0.95, 0.80, 0.17), strength: 1.0, fromLeft: false, noiseAlpha: 0.08,
        render: { drawSupermarketThermal(left: 600, top: 300) }
    ),
    PhotoSpec(
        file: "03-restaurant-senior-service.jpg", seed: 1107, kind: "paper", exifDate: "2026:12:20 09:18:00",
        desktop: rgb(0.24, 0.26, 0.28), lightColor: rgb(1.0, 0.92, 0.78, 0.18), strength: 1.0, fromLeft: true, noiseAlpha: 0.075,
        render: { drawRestaurant(left: 280, top: 230) }
    ),
    PhotoSpec(
        file: "04-pharmacy-qr-marks.jpg", seed: 1109, kind: "paper", exifDate: "2026:12:20 09:26:00",
        desktop: rgb(0.42, 0.43, 0.41), lightColor: rgb(0.94, 1.0, 0.96, 0.16), strength: 0.95, fromLeft: false, noiseAlpha: 0.075,
        render: { drawPharmacy(left: 300, top: 220) }
    ),
    PhotoSpec(
        file: "05-fuel-qr-marks.jpg", seed: 1111, kind: "paper", exifDate: "2026:12:20 09:33:00",
        desktop: rgb(0.31, 0.33, 0.36), lightColor: rgb(0.94, 0.97, 1.0, 0.15), strength: 1.05, fromLeft: true, noiseAlpha: 0.08,
        render: { drawFuel(left: 260, top: 230) }
    ),
    PhotoSpec(
        file: "06-official-receipt-handwritten.jpg", seed: 1113, kind: "paper", exifDate: "2026:12:20 09:40:00",
        desktop: rgb(0.45, 0.37, 0.29), lightColor: rgb(1.0, 0.93, 0.78, 0.18), strength: 1.0, fromLeft: false, noiseAlpha: 0.075,
        render: { drawOfficialHandwritten(left: 360, top: 180) }
    ),
    PhotoSpec(
        file: "07-electric-bill-qr-marks.jpg", seed: 1105, kind: "paper", exifDate: "2026:12:20 09:47:00",
        desktop: rgb(0.36, 0.39, 0.42), lightColor: rgb(0.95, 0.98, 1.0, 0.16), strength: 1.0, fromLeft: true, noiseAlpha: 0.075,
        render: { drawElectricBill(left: 300, top: 220) }
    ),
    PhotoSpec(
        file: "08-water-bill-qr-marks.jpg", seed: 1106, kind: "paper", exifDate: "2026:12:20 09:54:00",
        desktop: rgb(0.37, 0.38, 0.36), lightColor: rgb(0.94, 1.0, 0.97, 0.15), strength: 0.95, fromLeft: false, noiseAlpha: 0.075,
        render: { drawWaterBill(left: 280, top: 240) }
    ),
    PhotoSpec(
        file: "09-ewallet-payment-sent.jpg", seed: 1115, kind: "wallet", exifDate: "2026:12:20 10:01:00",
        desktop: rgb(0.03, 0.34, 0.55), lightColor: rgb(1.0, 1.0, 1.0, 0.12), strength: 0.62, fromLeft: true, noiseAlpha: 0.055,
        render: { drawBayanWallet() }
    ),
    PhotoSpec(
        file: "10-cafe-wifi-password.jpg", seed: 1117, kind: "paper", exifDate: "2026:12:20 10:08:00",
        desktop: rgb(0.30, 0.28, 0.26), lightColor: rgb(1.0, 0.90, 0.76, 0.18), strength: 1.0, fromLeft: true, noiseAlpha: 0.075,
        render: { drawCafeSlip(left: 380, top: 270) }
    ),
    PhotoSpec(
        file: "11-carinderia-p-slip.jpg", seed: 1119, kind: "paper", exifDate: "2026:12:20 10:15:00",
        desktop: rgb(0.44, 0.42, 0.38), lightColor: rgb(1.0, 0.95, 0.84, 0.17), strength: 1.0, fromLeft: false, noiseAlpha: 0.08,
        render: { drawCarinderiaSlip(left: 330, top: 280) }
    ),
    PhotoSpec(
        file: "12-laundry-no-currency.jpg", seed: 1122, kind: "paper", exifDate: "2026:12:20 10:22:00",
        desktop: rgb(0.33, 0.36, 0.40), lightColor: rgb(0.92, 0.97, 1.0, 0.16), strength: 1.0, fromLeft: true, noiseAlpha: 0.075,
        render: { drawLaundrySlip(left: 350, top: 300) }
    ),
]

let args = CommandLine.arguments
guard args.count == 2 else {
    fputs("usage: swift scripts/draw_receipt_photos.swift <output-folder>\n", stderr)
    exit(2)
}
let output = URL(fileURLWithPath: args[1], isDirectory: true)
let fm = FileManager.default
try fm.createDirectory(at: output, withIntermediateDirectories: true)
var totalBytes = 0
for spec in specs {
    let upright = makePhoto(spec)
    let stored = storedLandscape(from: upright)
    let url = output.appendingPathComponent(spec.file)
    try writeJPEG(stored, to: url, spec: spec)
    let bytes = (try fm.attributesOfItem(atPath: url.path)[.size] as? NSNumber)?.intValue ?? 0
    totalBytes += bytes
    print("\(spec.file) \(displayW)x\(displayH) displayed / \(storedW)x\(storedH) stored / orientation 6 / \(bytes) bytes")
}
print("total JPEG bytes=\(totalBytes) files=\(specs.count)")
