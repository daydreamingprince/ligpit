import AppKit
import CoreImage
import Foundation

// Draws the invented QR exam pictures with real system fonts.
// Usage: swift scripts/draw_qr_exam.swift <output-folder>
// The fonts stay on the Mac; only the drawn pictures and words list are written.

struct Item {
    let kind: String
    let name: String
    let lines: [String]
    let payload: String
    let layout: String
    let accent: NSColor
    let font: String
}

func wifiPayload(_ ssid: String, _ password: String) -> String {
    "WIFI:T:WPA;S:\(ssid);P:\(password);;"
}

func tlv(_ id: String, _ value: String) -> String {
    String(format: "%@%02d%@", id, value.utf8.count, value)
}

func crc16(_ text: String) -> String {
    var crc: UInt16 = 0xFFFF
    for byte in Array(text.utf8) {
        crc ^= UInt16(byte) << 8
        for _ in 0..<8 {
            if crc & 0x8000 != 0 {
                crc = (crc << 1) ^ 0x1021
            } else {
                crc = crc << 1
            }
        }
    }
    return String(format: "%04X", crc)
}

func paymentPayload(_ account: String, _ name: String) -> String {
    var body = ""
    body += tlv("00", "01")
    body += tlv("01", "12")
    body += tlv("02", account)
    let header = body + "6304"
    return header + crc16(header)
}

func contactPayload(_ name: String, _ org: String) -> String {
    "BEGIN:VCARD\nFN:\(name)\nEND:VCARD"
}

let linkPayloads = [
    "https://ex.t/m",
    "https://ex.t/s",
    "https://ex.t/i",
    "https://ex.t/b",
]

let colors: [NSColor] = [
    NSColor(calibratedRed: 0.08, green: 0.36, blue: 0.46, alpha: 1),
    NSColor(calibratedRed: 0.32, green: 0.18, blue: 0.48, alpha: 1),
    NSColor(calibratedRed: 0.62, green: 0.25, blue: 0.12, alpha: 1),
    NSColor(calibratedRed: 0.10, green: 0.32, blue: 0.18, alpha: 1),
    NSColor(calibratedRed: 0.12, green: 0.21, blue: 0.40, alpha: 1),
    NSColor(calibratedRed: 0.48, green: 0.12, blue: 0.26, alpha: 1),
]

let paperLines: [[String]] = [
    ["KAPE NI JUAN", "Coffee 120.00", "Muffin 85.00", "Total 205.00", "April 10 2026"],
    ["KAPE NI JUAN", "Kape 120.00", "Muffin 85.00", "Kabuuang Halaga 205.00", "Petsa ng Pagbili 2026-04-10"],
    ["COFFEE CART", "Latte 150.00", "Total 150.00", "OR No. 4455", "Apr 10 2026"],
    ["Payment sent", "Amount ₱500.00", "Date Apr 10 2026", "Reference No. 778899"],
    ["Naipadala", "Halaga ₱1,250.00", "Petsa 2026-04-10", "Reference No. 552211"],
    ["Payment sent", "Amount ₱250.00", "Reference No. 991100", "April 10 2026"],
    ["PARKING TICKET", "Ticket No. 12345", "In 08:00 Out 10:00", "Paid 60.00"],
    ["PARKING STUB", "Job No. P-2233", "Entry 09:15 Exit 11:45", "Paid 90.00", "04/10/2026"],
    ["TIKET SA PAGPARK", "Ticket No. 7788", "Paid 45.00", "Petsa 2026-04-10"],
    ["WARRANTY CARD", "Serial No. ABC123", "Valid until 2027-01-01", "Model X"],
    ["GUARANTEE CARD", "Serial No. ZZ-4455", "Valid through 2027-06-30", "Model K"],
    ["GARANTIYA", "Serial 998877", "Valid Hanggang 2027-03-31", "Model P"],
    ["PRODUCT WARRANTY", "Serial No. 1234-ABCD", "Valid until 2028-01-01", "Keep this card"],
    ["WATER BILL", "Account No. 001122", "Due Date 2026-04-30", "Amount Due ₱450.00"],
    ["SINGIL SA TUBIG", "Numero ng Account 334455", "Takdang Petsa 2026-05-15", "Halagang Dapat Bayaran ₱620.00"],
    ["WATER STUB", "Account No. 778899", "Due 2026-04-25", "Amount Due ₱380.00"],
    ["LIBRARY CARD", "Borrower: Invented Person", "Due Date 2026-05-01", "Card No. 4455"],
    ["CITY LIBRARY", "Member: Invented Person", "Due Date 2026-05-20", "Account No. L-7788"],
    ["KARD NG AHAN", "Tagapaghiram: Invented Person", "Takdang Petsa 2026-06-01", "Card No. 2233"],
    ["REPAIR SLIP", "Deposit 100.00", "Balance 250.00", "Date 2026-04-10"],
    ["SERVICE REPAIR", "Deposit ₱150.00", "Balance ₱300.00", "Job No. 5566"],
    ["REPAIR SLIP", "Deposito 100.00", "Balanse 250.00", "Petsa 2026-04-10"],
    ["HARDWARE RECEIPT", "OR No. 12345", "Screws 25.00", "Nails 30.00", "Paint 180.00", "Brush 45.00", "Tape 20.00", "Gloves 35.00", "Sandpaper 15.00", "Tool box 220.00", "Wrench 120.00", "Bolt pack 40.00", "Washers 10.00", "Hooks 25.00", "Total 765.00", "Cash 800.00", "Change 35.00", "Date of purchase 2026-04-10"],
    ["INVOICE", "Invoice No. 4455", "Total 1,250.00", "Due 2026-05-01"],
    ["RECEIPT", "Coffee 80.00", "Total 80.00"],
    ["ELECTRIC BILL", "Account No. 112233", "Amount Due ₱1,200.00", "Due Date 2026-05-10"],
    ["PAID SLIP", "Paid 500.00", "Change 20.00", "Total 480.00", "April 10 2026"],
    ["DEPOSIT SLIP", "Deposit 1,000.00", "Reference No. 667788", "Date 2026-04-10"],
    ["STORE RECEIPT", "Date of Purchase 2026-04-10", "Total 250.00"],
    ["RESIBO", "Binili: 2 items", "Kabuuang Halaga 180.00", "Petsa ng Pagbili 2026-04-10"],
]

let codeWords: [[String]] = [
    ["Guest Wi-Fi", "Password below"],
    ["Free Wi-Fi", "Connect here"],
    ["Libreng Wi-Fi", "Kumonekta dito"],
    ["Pay here,", "all banks and wallets"],
    ["Scan to pay", "All banks and wallets"],
    ["Pay here", "GCash or bank"],
    ["Magbayad dito", "Lahat ng bangko"],
    ["Scan to connect", "Invented Shop"],
    ["Contact us", "Invented Person"],
    ["Save our contact", "Invented Works"],
    ["Scan for our menu"],
    ["Our website", "Invented Shop"],
    ["Visit us online"],
    ["Open our page"],
    ["Scan here", "For details"],
    ["Learn more", "Invented Community"],
    ["I-scan ang menu"],
    ["Follow us", "Invented Shop"],
    ["Join our group"],
    ["Download our app"],
    ["Book a table", "Invented Cafe"],
    ["View our gallery"],
    ["Tap for info"],
    ["Shop online", "Invented Store"],
    ["Guest network", "Scan to join"],
    ["Home Wi-Fi", "Password below"],
    ["Tap to pay", "Banks and wallets"],
    ["Meet our team", "Invented Studio"],
    ["Event info", "Scan at gate"],
    ["Scan for map", "Invented Hall"],
]

func makeItems() -> [Item] {
    var items: [Item] = []
    let paperNames = [
        "p01-coffee-en", "p02-coffee-fil", "p03-coffee-or", "p04-sent-en", "p05-sent-fil",
        "p06-sent-ref", "p07-parking", "p08-parking-job", "p09-parking-fil", "p10-warranty",
        "p11-guarantee", "p12-warranty-fil", "p13-warranty-four", "p14-water", "p15-water-fil",
        "p16-water-stub", "p17-library", "p18-library-account", "p19-library-fil", "p20-repair",
        "p21-repair-job", "p22-repair-fil", "p23-hardware-18", "p24-invoice", "p25-receipt",
        "p26-electric", "p27-paid", "p28-deposit", "p29-purchase-date", "p30-resibo",
    ]
    let paperFonts = ["Helvetica Neue", "Arial", "Menlo", "Georgia", "Courier New"]
    for index in 0..<30 {
        let payload = "https://ex.t/p\(index + 1)"
        let layout = index == 22 ? "hardware" : (index >= 3 && index <= 5 ? "wallet" : (index >= 6 && index <= 8 ? "ticket" : (index >= 16 && index <= 18 ? "card" : "paper")))
        items.append(Item(
            kind: "paper",
            name: paperNames[index],
            lines: paperLines[index],
            payload: payload,
            layout: layout,
            accent: colors[index % colors.count],
            font: paperFonts[index % paperFonts.count]
        ))
    }
    let codeNames = [
        "c01-wifi-guest", "c02-wifi-free", "c03-wifi-fil", "c04-pay-banks", "c05-pay-scan",
        "c06-pay-gcash", "c07-pay-fil", "c08-contact-shop", "c09-contact-person", "c10-contact-save",
        "c11-link-menu", "c12-link-site", "c13-link-visit", "c14-link-open", "c15-link-details",
        "c16-link-learn", "c17-link-menu-fil", "c18-link-follow", "c19-link-join", "c20-link-app",
        "c21-link-book", "c22-link-gallery", "c23-link-tap", "c24-link-shop", "c25-wifi-network",
        "c26-wifi-home", "c27-pay-tap", "c28-contact-team", "c29-link-event", "c30-link-map",
    ]
    let codeFonts = ["Helvetica Neue", "Arial", "Menlo", "Georgia"]
    for index in 0..<30 {
        let payload: String
        let layout: String
        if index < 3 || index == 24 || index == 25 {
            payload = wifiPayload("N\(index + 1)", "P\(index + 1)")
            layout = "wifi"
        } else if index < 7 || index == 26 {
            payload = paymentPayload("A\(index + 1)7788", "Joy")
            layout = "payment"
        } else if index < 10 || index == 27 {
            payload = contactPayload("D\(index + 1)", "Work")
            layout = "contact"
        } else {
            payload = linkPayloads[index % linkPayloads.count]
            layout = "link"
        }
        items.append(Item(
            kind: "code",
            name: codeNames[index],
            lines: codeWords[index],
            payload: payload,
            layout: layout,
            accent: colors[index % colors.count],
            font: codeFonts[index % codeFonts.count]
        ))
    }
    return items
}

func qrCGImage(_ payload: String) -> CGImage? {
    let context = CIContext(options: nil)
    guard let filter = CIFilter(name: "CIQRCodeGenerator") else { return nil }
    filter.setValue(Data(payload.utf8), forKey: "inputMessage")
    filter.setValue("L", forKey: "inputCorrectionLevel")
    guard let output = filter.outputImage else { return nil }
    let extent = output.extent.integral
    return context.createCGImage(output, from: extent)
}

func logicalSize(_ item: Item, index: Int) -> (Int, Int) {
    if item.kind == "paper" {
        if index == 22 {
            return (124, 236)
        }
        let width = 116 + (index % 10) * 2
        let bodyLines = max(0, item.lines.count - 1)
        let extraRows = CGFloat(max(0, bodyLines - 1))
        let needed = 27.0 + extraRows * 11.4 + 9.0 + 72.0 + 6.0
        let height = max(134, Int(ceil(needed))) + index / 10
        return (width, height)
    }
    return (116 + (index % 10) * 2, 150 + (index / 10) * 3)
}

func drawText(_ text: String, x: CGFloat, top: CGFloat, font: NSFont, color: NSColor, right: Bool = false, canvasHeight: CGFloat, scale: CGFloat) {
    let attributes: [NSAttributedString.Key: Any] = [
        .font: font,
        .foregroundColor: color,
    ]
    let attributed = NSAttributedString(string: text, attributes: attributes)
    let size = attributed.size()
    let px = right ? canvasHeight * 0 + x * scale - size.width : x * scale
    let py = canvasHeight - top * scale - size.height
    attributed.draw(at: NSPoint(x: max(0, px), y: max(0, py)))
}

func font(_ name: String, size: CGFloat, bold: Bool, scale: CGFloat) -> NSFont {
    let scaled = size * 0.82 * scale
    if bold {
        if let base = NSFont(name: name, size: scaled) {
            return NSFontManager.shared.convert(base, toHaveTrait: .boldFontMask)
        }
        return NSFont.boldSystemFont(ofSize: scaled)
    }
    return NSFont(name: name, size: scaled) ?? NSFont.systemFont(ofSize: scaled)
}

func fillRect(_ rect: NSRect, color: NSColor) {
    color.setFill()
    rect.fill()
}

func drawQR(_ payload: String, x: CGFloat, top: CGFloat, side: CGFloat, canvasHeight: CGFloat, scale: CGFloat) {
    let pxX = x * scale
    let pxY = canvasHeight - (top + side) * scale
    let sidePx = side * scale
    fillRect(NSRect(x: pxX, y: pxY, width: sidePx, height: sidePx), color: .white)
    guard let cg = qrCGImage(payload) else { return }
    // CoreImage already adds a small white border. Draw it at 84% of the
    // square so the white square also leaves a quiet zone around it.
    let inset = sidePx * 0.08
    let image = NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
    NSGraphicsContext.current?.imageInterpolation = .none
    image.draw(
        in: NSRect(x: pxX + inset, y: pxY + inset, width: sidePx - 2 * inset, height: sidePx - 2 * inset),
        from: .zero,
        operation: .copy,
        fraction: 1.0,
        respectFlipped: false,
        hints: nil
    )
}

func render(_ item: Item, index: Int, scale: CGFloat) -> NSBitmapImageRep {
    let (logicalW, logicalH) = logicalSize(item, index: index)
    let width = Int(CGFloat(logicalW) * scale)
    let height = Int(CGFloat(logicalH) * scale)
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: width,
        pixelsHigh: height,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .deviceRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    )!
    rep.size = NSSize(width: width, height: height)
    let context = NSGraphicsContext(bitmapImageRep: rep)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = context
    context.imageInterpolation = .none
    let cg = context.cgContext
    cg.setShouldAntialias(true)
    let canvasHeight = CGFloat(height)
    let ink = NSColor(calibratedRed: 0.09, green: 0.09, blue: 0.11, alpha: 1)
    let paperBg = NSColor(calibratedRed: 0.985, green: 0.98, blue: 0.96, alpha: 1)
    fillRect(NSRect(x: 0, y: 0, width: width, height: height), color: paperBg)

    if item.kind == "paper" {
        let lines = item.lines
        let header = lines[0]
        let body = Array(lines.dropFirst())
        let accent = item.accent
        let hardware = item.layout == "hardware"
        let topBand: CGFloat = hardware ? 22 : 22
        fillRect(NSRect(x: 0, y: canvasHeight - topBand * scale, width: CGFloat(width), height: topBand * scale), color: accent)
        drawText(header, x: 7, top: 6, font: font("Helvetica Neue", size: 10.5, bold: true, scale: scale), color: .white, canvasHeight: canvasHeight, scale: scale)
        if item.layout == "wallet" {
            drawText("9:41", x: 8, top: 1, font: font("Helvetica Neue", size: 6, bold: false, scale: scale), color: .white, canvasHeight: canvasHeight, scale: scale)
        }
        var y: CGFloat = topBand + 5
        let qrSide: CGFloat = 72
        let qrLeft = CGFloat(logicalW) - qrSide - 5
        let qrTop = CGFloat(logicalH) - qrSide - 4
        let bodyStep: CGFloat = hardware ? 7.5 : 11.4
        for (lineIndex, line) in body.enumerated() {
            let bold = hardware ? line.contains("Total") || line.contains("Cash") || line.contains("Change") || line.contains("OR No") || line.contains("Date") || lineIndex == 0 : lineIndex == 0 || lineIndex == body.count - 1
            let size: CGFloat = hardware ? 7.2 : (lineIndex == body.count - 1 && body.count >= 3 ? 8.8 : 9.0)
            let color = lineIndex == 0 && hardware ? accent : ink
            drawText(line, x: 7, top: y, font: font(item.font, size: size, bold: bold, scale: scale), color: color, canvasHeight: canvasHeight, scale: scale)
            y += bodyStep
        }
        drawQR(item.payload, x: qrLeft, top: qrTop, side: qrSide, canvasHeight: canvasHeight, scale: scale)
    } else {
        let accent = item.accent
        let lines = item.lines
        let isColorCard = index % 3 == 1
        let bg = isColorCard ? accent : NSColor.white
        fillRect(NSRect(x: 0, y: 0, width: width, height: height), color: bg)
        let textColor = isColorCard ? NSColor.white : ink
        if index % 4 == 0 {
            fillRect(NSRect(x: 0, y: canvasHeight - 13 * scale, width: CGFloat(width), height: 13 * scale), color: isColorCard ? NSColor(white: 1, alpha: 0.22) : accent)
            drawText("9:41", x: 7, top: 2, font: font("Helvetica Neue", size: 6.5, bold: true, scale: scale), color: .white, canvasHeight: canvasHeight, scale: scale)
            drawText(lines.joined(separator: " "), x: 34, top: 2, font: font("Helvetica Neue", size: 6, bold: false, scale: scale), color: .white, canvasHeight: canvasHeight, scale: scale)
        }
        var y: CGFloat = index % 4 == 0 ? 17 : 7
        let tiers = lines
        for (lineIndex, line) in tiers.enumerated() {
            let size: CGFloat = lineIndex == 0 ? 11 : 9.5
            drawText(line, x: 7, top: y, font: font(item.font, size: size, bold: lineIndex == 0, scale: scale), color: textColor, canvasHeight: canvasHeight, scale: scale)
            y += lineIndex == 0 ? 14 : 12
        }
        let qrSide: CGFloat = 108
        let qrLeft = (CGFloat(logicalW) - qrSide) / 2
        let qrTop = max(y + 1, CGFloat(logicalH) - qrSide - 3)
        drawQR(item.payload, x: qrLeft, top: min(qrTop, CGFloat(logicalH) - qrSide - 3), side: qrSide, canvasHeight: canvasHeight, scale: scale)
    }

    NSGraphicsContext.restoreGraphicsState()
    return rep
}

let args = CommandLine.arguments
guard args.count == 2 else {
    fputs("usage: swift scripts/draw_qr_exam.swift <output-folder>\n", stderr)
    exit(2)
}
let output = URL(fileURLWithPath: args[1], isDirectory: true)
let fm = FileManager.default
try? fm.removeItem(at: output)
try fm.createDirectory(at: output, withIntermediateDirectories: true)
try fm.createDirectory(at: output.appendingPathComponent("papers"), withIntermediateDirectories: true)
try fm.createDirectory(at: output.appendingPathComponent("codes"), withIntermediateDirectories: true)
let items = makeItems()
var manifest = "kind\tname\twidth\theight\twords\n"
var totalBytes = 0
for (index, item) in items.enumerated() {
    let folder = item.kind == "paper" ? "papers" : "codes"
    let single = render(item, index: index, scale: 1)
    let double = render(item, index: index, scale: 2)
    let pngFiles = [("\(item.name).png", single), ("\(item.name)@2x.png", double)]
    for (name, rep) in pngFiles {
        let data = rep.representation(using: .png, properties: [:])!
        let url = output.appendingPathComponent(folder).appendingPathComponent(name)
        try data.write(to: url)
        totalBytes += data.count
    }
    let jpegProps: [NSBitmapImageRep.PropertyKey: Any] = [.compressionFactor: 0.7]
    let jpgFiles = [("\(item.name).jpg", single)]
    for (name, rep) in jpgFiles {
        let data = rep.representation(using: .jpeg, properties: jpegProps)!
        let url = output.appendingPathComponent(folder).appendingPathComponent(name)
        try data.write(to: url)
        totalBytes += data.count
    }
    let (w, h) = logicalSize(item, index: index)
    let words = item.lines.joined(separator: "\\n")
    manifest += "\(item.kind)\t\(item.name)\t\(w)\t\(h)\t\(words)\n"
}
try manifest.write(to: output.appendingPathComponent("exam.tsv"), atomically: true, encoding: .utf8)
print("pictures bytes=\(totalBytes) files=\(items.count * 3) manifest_bytes=\(manifest.utf8.count)")
