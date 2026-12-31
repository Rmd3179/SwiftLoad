// Renders the SwiftLoad app icon (brand gradient + download glyph) at a given
// pixel size and writes a PNG. Usage: icon.swift <size> <out.png>
import CoreGraphics
import ImageIO
import Foundation
import UniformTypeIdentifiers

let args = CommandLine.arguments
guard args.count == 3, let size = Double(args[1]) else { exit(1) }
let out = URL(fileURLWithPath: args[2])

let cs = CGColorSpaceCreateDeviceRGB()
let ctx = CGContext(data: nil, width: Int(size), height: Int(size), bitsPerComponent: 8,
                    bytesPerRow: 0, space: cs,
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
let s = CGFloat(size)

// Rounded-rect plate with the 135deg brand gradient.
let radius = s * 0.225
let plate = CGPath(roundedRect: CGRect(x: 0, y: 0, width: s, height: s),
                   cornerWidth: radius, cornerHeight: radius, transform: nil)
ctx.saveGState()
ctx.addPath(plate)
ctx.clip()
let c1 = CGColor(red: 0x0B / 255.0, green: 0x7C / 255.0, blue: 0xF0 / 255.0, alpha: 1)
let c2 = CGColor(red: 0x0A / 255.0, green: 0x63 / 255.0, blue: 0xD8 / 255.0, alpha: 1)
let c3 = CGColor(red: 0x12 / 255.0, green: 0xBD / 255.0, blue: 0xC5 / 255.0, alpha: 1)
let grad = CGGradient(colorsSpace: cs, colors: [c1, c2, c3] as CFArray,
                      locations: [0, 0.45, 1])!
// 135deg in CSS terms points to the bottom-right; CG y grows upward.
let half = s * 0.70710678
ctx.drawLinearGradient(grad, start: CGPoint(x: s / 2 - half, y: s / 2 + half),
                       end: CGPoint(x: s / 2 + half, y: s / 2 - half), options: [])
ctx.restoreGState()

// Download glyph: slint viewbox 24, 72% of the plate, 14% inset, stroke 2.1.
let scale = (s * 0.72) / 24.0
let off = s * 0.14
func pt(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
    CGPoint(x: off + x * scale, y: s - (off + y * scale))
}
let strokes: [[(CGFloat, CGFloat)]] = [
    [(7, 4), (7, 12)], [(4.5, 9.5), (7, 12), (9.5, 9.5)],
    [(17, 4), (17, 12)], [(14.5, 9.5), (17, 12), (19.5, 9.5)],
    [(12, 5), (12, 18)], [(8, 14), (12, 18), (16, 14)],
]
ctx.setStrokeColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
ctx.setLineWidth(2.1 * scale)
ctx.setLineCap(.round)
ctx.setLineJoin(.round)
for stroke in strokes {
    ctx.beginPath()
    ctx.move(to: pt(stroke[0].0, stroke[0].1))
    for p in stroke.dropFirst() { ctx.addLine(to: pt(p.0, p.1)) }
    ctx.strokePath()
}

guard let img = ctx.makeImage() else { exit(2) }
let dest = CGImageDestinationCreateWithURL(out as CFURL, UTType.png.identifier as CFString, 1, nil)!
CGImageDestinationAddImage(dest, img, nil)
CGImageDestinationFinalize(dest)
print("wrote \(out.path) \(Int(size))px")