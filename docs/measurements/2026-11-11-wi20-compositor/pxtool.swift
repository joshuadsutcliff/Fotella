// pxtool: raw pixel colour counts and crops of a PNG, no colour conversion.
// usage: pxtool count <png> <minpx> | pxtool crop <png> <x> <y> <w> <h> <out> | pxtool icc <out>
import Foundation
import CoreGraphics
import ImageIO
import UniformTypeIdentifiers

func load(_ p: String) -> CGImage {
    let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: p) as CFURL, nil)!
    return CGImageSourceCreateImageAtIndex(src, 0, nil)!
}
let a = CommandLine.arguments
switch a[1] {
case "count":
    let img = load(a[2])
    let minpx = Int(a[3])!
    let data = img.dataProvider!.data! as Data
    let bpr = img.bytesPerRow, bpp = img.bitsPerPixel / 8
    let info = img.bitmapInfo.rawValue
    let alphaFirst = [CGImageAlphaInfo.premultipliedFirst.rawValue, CGImageAlphaInfo.first.rawValue, CGImageAlphaInfo.noneSkipFirst.rawValue].contains(img.alphaInfo.rawValue)
    let little = (info & CGBitmapInfo.byteOrderMask.rawValue) == CGBitmapInfo.byteOrder32Little.rawValue
    print("size \(img.width)x\(img.height) bpp \(bpp) bpc \(img.bitsPerComponent) alpha \(img.alphaInfo.rawValue) little \(little) space \(img.colorSpace?.name as String? ?? "nil")")
    var counts: [UInt32: Int] = [:]
    data.withUnsafeBytes { (b: UnsafeRawBufferPointer) in
        for y in 0..<img.height { for x in 0..<img.width {
            let o = y * bpr + x * bpp
            var r = b[o], g = b[o+1], bl = b[o+2]
            if bpp == 4 {
                // BGRA
                if little && alphaFirst {
                    bl = b[o]
                    g = b[o+1]
                    r = b[o+2]
                }
                // ARGB
                else if alphaFirst {
                    r = b[o+1]
                    g = b[o+2]
                    bl = b[o+3]
                }
            }
            counts[UInt32(r) << 16 | UInt32(g) << 8 | UInt32(bl), default: 0] += 1
        }}
    }
    for (k, n) in counts.sorted(by: { $0.value > $1.value }) where n >= minpx {
        print("[\(k >> 16), \((k >> 8) & 255), \(k & 255)] \(n)")
    }
case "bbox":
    let img = load(a[2])
    let want = a[3].split(separator: ",").map { UInt8($0)! }
    let data = img.dataProvider!.data! as Data
    var (x0, y0, x1, y1) = (Int.max, Int.max, -1, -1)
    data.withUnsafeBytes { (b: UnsafeRawBufferPointer) in
        for y in 0..<img.height { for x in 0..<img.width {
            let o = y * img.bytesPerRow + x * 4
            if b[o] == want[0] && b[o+1] == want[1] && b[o+2] == want[2] {
                x0 = min(x0, x)
                y0 = min(y0, y)
                x1 = max(x1, x)
                y1 = max(y1, y)
            }
        }}
    }
    print("\(x0) \(y0) \(x1) \(y1)")
case "crop":
    let img = load(a[2])
    let r = CGRect(x: Int(a[3])!, y: Int(a[4])!, width: Int(a[5])!, height: Int(a[6])!)
    let c = img.cropping(to: r)!
    let d = CGImageDestinationCreateWithURL(URL(fileURLWithPath: a[7]) as CFURL, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(d, c, nil)
    print(CGImageDestinationFinalize(d))
case "icc":
    let cs = CGDisplayCopyColorSpace(CGMainDisplayID())
    let icc = cs.copyICCData()! as Data
    try! icc.write(to: URL(fileURLWithPath: a[2]))
    print("wrote \(icc.count) bytes")
default: print("usage")
}
