import Foundation
import CoreGraphics
import ImageIO
import CoreText
import PDFKit
import AppKit

// Thread-safe small LRU cache for open PDFDocuments so page flipping stays instant.
private final class PdfCache: @unchecked Sendable {
    static let shared = PdfCache()
    private let lock = NSLock()
    private struct Entry {
        let key: String
        let mtime: Double
        let doc: PDFDocument
        var lastUsed: UInt64
    }
    private var entries: [Entry] = []
    private var tick: UInt64 = 0

    func get(path: String) -> PDFDocument? {
        let url = URL(fileURLWithPath: path)
        let attrs = try? FileManager.default.attributesOfItem(atPath: path)
        let mtime = (attrs?[.modificationDate] as? Date)?.timeIntervalSince1970 ?? 0

        lock.lock()
        defer { lock.unlock() }
        tick += 1
        if let idx = entries.firstIndex(where: { $0.key == path && $0.mtime == mtime }) {
            entries[idx].lastUsed = tick
            return entries[idx].doc
        }
        guard let doc = PDFDocument(url: url) else { return nil }
        entries.removeAll { $0.key == path }
        if entries.count >= 4, let oldest = entries.enumerated().min(by: { $0.element.lastUsed < $1.element.lastUsed })?.offset {
            entries.remove(at: oldest)
        }
        entries.append(Entry(key: path, mtime: mtime, doc: doc, lastUsed: tick))
        return doc
    }
}

private func rustString(_ ptr: UnsafePointer<UInt8>?, _ len: Int) -> String? {
    guard let ptr = ptr, len >= 0 else { return nil }
    let buf = UnsafeBufferPointer(start: ptr, count: len)
    return String(bytes: buf, encoding: .utf8)
}

private func allocCopy(_ bytes: [UInt8]) -> (UnsafeMutablePointer<UInt8>?, Int) {
    if bytes.isEmpty { return (nil, 0) }
    guard let raw = malloc(bytes.count) else { return (nil, 0) }
    let dst = raw.assumingMemoryBound(to: UInt8.self)
    bytes.withUnsafeBytes { src in
        if let base = src.baseAddress {
            memcpy(dst, base, bytes.count)
        }
    }
    return (dst, bytes.count)
}

private func allocString(_ s: String) -> (UnsafeMutablePointer<UInt8>?, Int) {
    return allocCopy(Array(s.utf8))
}

private func renderCGImageToRGBA(_ img: CGImage, targetW: Int, targetH: Int) -> (UnsafeMutablePointer<UInt8>?, Int, Int) {
    let w = max(1, targetW)
    let h = max(1, targetH)
    let byteCount = w * h * 4
    guard let raw = calloc(1, byteCount) else { return (nil, 0, 0) }
    let colorSpace = CGColorSpaceCreateDeviceRGB()
    let bitmapInfo = CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
    guard let ctx = CGContext(
        data: raw,
        width: w,
        height: h,
        bitsPerComponent: 8,
        bytesPerRow: w * 4,
        space: colorSpace,
        bitmapInfo: bitmapInfo
    ) else {
        free(raw)
        return (nil, 0, 0)
    }
    ctx.interpolationQuality = .high
    ctx.draw(img, in: CGRect(x: 0, y: 0, width: w, height: h))
    // Unpremultiply so straight RGBA8 stays crisp on transparent PNG/SVG/Mermaid overlays
    let px = raw.assumingMemoryBound(to: UInt8.self)
    var i = 0
    while i < byteCount {
        let a = Int(px[i + 3])
        if a > 0 && a < 255 {
            px[i]     = UInt8(min(255, (Int(px[i])     * 255 + a / 2) / a))
            px[i + 1] = UInt8(min(255, (Int(px[i + 1]) * 255 + a / 2) / a))
            px[i + 2] = UInt8(min(255, (Int(px[i + 2]) * 255 + a / 2) / a))
        }
        i += 4
    }
    return (px, w, h)
}

@_cdecl("prev_macos_free")
public func prev_macos_free(_ ptr: UnsafeMutableRawPointer?) {
    if let ptr = ptr {
        free(ptr)
    }
}

@_cdecl("prev_macos_decode_image")
public func prev_macos_decode_image(
    _ pathPtr: UnsafePointer<UInt8>?,
    _ pathLen: Int,
    _ frameIdx: Int,
    _ maxDim: Int,
    _ outRgba: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outW: UnsafeMutablePointer<UInt32>?,
    _ outH: UnsafeMutablePointer<UInt32>?,
    _ outFrames: UnsafeMutablePointer<UInt32>?,
    _ outDelayMs: UnsafeMutablePointer<UInt32>?,
    _ outMeta: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outMetaLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let path = rustString(pathPtr, pathLen) else { return -1 }
    let url = URL(fileURLWithPath: path) as CFURL
    guard let src = CGImageSourceCreateWithURL(url, nil) else { return -2 }
    let count = CGImageSourceGetCount(src)
    guard count > 0 else { return -3 }
    let idx = max(0, min(frameIdx, count - 1))

    var delayMs: UInt32 = 100
    var metaLines: [String] = []
    if let props = CGImageSourceCopyPropertiesAtIndex(src, idx, nil) as? [CFString: Any] {
        if let pw = props[kCGImagePropertyPixelWidth], let ph = props[kCGImagePropertyPixelHeight] {
            metaLines.append("Dimensions\t\(pw) x \(ph) px")
        }
        if let cm = props[kCGImagePropertyColorModel] {
            metaLines.append("Color Model\t\(cm)")
        }
        if let prof = props[kCGImagePropertyProfileName] {
            metaLines.append("Color Profile\t\(prof)")
        }
        if let depth = props[kCGImagePropertyDepth] {
            metaLines.append("Bit Depth\t\(depth)-bit")
        }
        if let dpiW = props[kCGImagePropertyDPIWidth] {
            metaLines.append("DPI\t\(dpiW)")
        }
        if count > 1 {
            metaLines.append("Frames\t\(count)")
        }
        if let tiff = props[kCGImagePropertyTIFFDictionary] as? [CFString: Any] {
            if let make = tiff[kCGImagePropertyTIFFMake], let model = tiff[kCGImagePropertyTIFFModel] {
                metaLines.append("Camera\t\(make) \(model)")
            }
        }
        if let exif = props[kCGImagePropertyExifDictionary] as? [CFString: Any] {
            if let dt = exif[kCGImagePropertyExifDateTimeOriginal] {
                metaLines.append("Captured\t\(dt)")
            }
            if let fnum = exif[kCGImagePropertyExifFNumber] {
                metaLines.append("Aperture\tf/\(fnum)")
            }
            if let iso = exif[kCGImagePropertyExifISOSpeedRatings] as? [Any], let first = iso.first {
                metaLines.append("ISO\t\(first)")
            }
        }
        if let gif = props[kCGImagePropertyGIFDictionary] as? [CFString: Any] {
            if let d = (gif[kCGImagePropertyGIFUnclampedDelayTime] as? Double) ?? (gif[kCGImagePropertyGIFDelayTime] as? Double), d > 0 {
                delayMs = UInt32(max(16, min(10000, Int(d * 1000.0))))
            }
        } else if let png = props[kCGImagePropertyPNGDictionary] as? [CFString: Any] {
            if let d = (png[kCGImagePropertyAPNGUnclampedDelayTime] as? Double) ?? (png[kCGImagePropertyAPNGDelayTime] as? Double), d > 0 {
                delayMs = UInt32(max(16, min(10000, Int(d * 1000.0))))
            }
        }
    }

    let cgImg: CGImage?
    if maxDim > 0 {
        let opts: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxDim,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        cgImg = CGImageSourceCreateThumbnailAtIndex(src, idx, opts as CFDictionary)
    } else {
        // Apply EXIF orientation automatically via full-size thumbnail transform if orientation != 1
        let props = CGImageSourceCopyPropertiesAtIndex(src, idx, nil) as? [CFString: Any]
        let orient = (props?[kCGImagePropertyOrientation] as? Int) ?? 1
        if orient != 1, let pw = props?[kCGImagePropertyPixelWidth] as? Int, let ph = props?[kCGImagePropertyPixelHeight] as? Int {
            let opts: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: max(pw, ph),
                kCGImageSourceShouldCacheImmediately: true,
            ]
            cgImg = CGImageSourceCreateThumbnailAtIndex(src, idx, opts as CFDictionary)
        } else {
            cgImg = CGImageSourceCreateImageAtIndex(src, idx, nil)
        }
    }

    guard let img = cgImg else { return -4 }
    let (rgba, w, h) = renderCGImageToRGBA(img, targetW: img.width, targetH: img.height)
    guard let rgbaPtr = rgba else { return -5 }

    outRgba?.pointee = rgbaPtr
    outW?.pointee = UInt32(w)
    outH?.pointee = UInt32(h)
    outFrames?.pointee = UInt32(count)
    outDelayMs?.pointee = delayMs

    if let outMeta = outMeta, let outMetaLen = outMetaLen {
        let (mPtr, mLen) = allocString(metaLines.joined(separator: "\n"))
        outMeta.pointee = mPtr
        outMetaLen.pointee = mLen
    }
    return 0
}

private func collectOutline(_ outline: PDFOutline, doc: PDFDocument, depth: Int, into lines: inout [String]) {
    for i in 0..<outline.numberOfChildren {
        guard let child = outline.child(at: i) else { continue }
        let label = (child.label ?? "").replacingOccurrences(of: "\t", with: " ").replacingOccurrences(of: "\n", with: " ")
        var pageNum = 0
        if let dest = child.destination, let page = dest.page {
            pageNum = doc.index(for: page) + 1
        } else if let act = child.action as? PDFActionGoTo, let page = act.destination.page {
            pageNum = doc.index(for: page) + 1
        }
        if !label.isEmpty {
            lines.append("\(depth)\t\(pageNum)\t\(label)")
        }
        if child.numberOfChildren > 0 && depth < 6 {
            collectOutline(child, doc: doc, depth: depth + 1, into: &lines)
        }
    }
}

@_cdecl("prev_macos_pdf_info")
public func prev_macos_pdf_info(
    _ pathPtr: UnsafePointer<UInt8>?,
    _ pathLen: Int,
    _ outPages: UnsafeMutablePointer<UInt32>?,
    _ outMeta: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outMetaLen: UnsafeMutablePointer<Int>?,
    _ outOutline: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outOutlineLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let path = rustString(pathPtr, pathLen) else { return -1 }
    guard let doc = PdfCache.shared.get(path: path) else { return -2 }

    outPages?.pointee = UInt32(doc.pageCount)

    var meta: [String] = ["Pages\t\(doc.pageCount)"]
    if doc.isEncrypted { meta.append("Encrypted\tYes (locked=\(doc.isLocked))") }
    if let p0 = doc.page(at: 0) {
        let b = p0.bounds(for: .mediaBox)
        meta.append(String(format: "Page Size\t%.0f x %.0f pt", b.width, b.height))
    }
    if let attrs = doc.documentAttributes {
        let map: [(PDFDocumentAttribute, String)] = [
            (.titleAttribute, "Title"),
            (.authorAttribute, "Author"),
            (.subjectAttribute, "Subject"),
            (.creatorAttribute, "Creator"),
            (.producerAttribute, "Producer"),
        ]
        for (k, label) in map {
            if let v = attrs[k] as? String, !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                let clean = v.replacingOccurrences(of: "\t", with: " ").replacingOccurrences(of: "\n", with: " ")
                meta.append("\(label)\t\(clean)")
            }
        }
    }
    if let outMeta = outMeta, let outMetaLen = outMetaLen {
        let (p, l) = allocString(meta.joined(separator: "\n"))
        outMeta.pointee = p
        outMetaLen.pointee = l
    }

    var outlineLines: [String] = []
    if let root = doc.outlineRoot {
        collectOutline(root, doc: doc, depth: 0, into: &outlineLines)
    }
    if let outOutline = outOutline, let outOutlineLen = outOutlineLen {
        let (p, l) = allocString(outlineLines.joined(separator: "\n"))
        outOutline.pointee = p
        outOutlineLen.pointee = l
    }
    return 0
}

@_cdecl("prev_macos_pdf_render_page")
public func prev_macos_pdf_render_page(
    _ pathPtr: UnsafePointer<UInt8>?,
    _ pathLen: Int,
    _ pageIdx: Int,
    _ maxW: Int,
    _ maxH: Int,
    _ outRgba: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outW: UnsafeMutablePointer<UInt32>?,
    _ outH: UnsafeMutablePointer<UInt32>?
) -> Int32 {
    guard let path = rustString(pathPtr, pathLen) else { return -1 }
    guard let doc = PdfCache.shared.get(path: path) else { return -2 }
    guard pageIdx >= 0 && pageIdx < doc.pageCount, let page = doc.page(at: pageIdx) else { return -3 }

    let box = page.bounds(for: .cropBox)
    let rot = ((page.rotation % 360) + 360) % 360
    let pageW = (rot == 90 || rot == 270) ? box.height : box.width
    let pageH = (rot == 90 || rot == 270) ? box.width : box.height
    guard pageW > 0 && pageH > 0 else { return -4 }

    let scale = min(Double(max(16, maxW)) / Double(pageW), Double(max(16, maxH)) / Double(pageH))
    let w = max(1, Int((Double(pageW) * scale).rounded()))
    let h = max(1, Int((Double(pageH) * scale).rounded()))
    let byteCount = w * h * 4
    guard let raw = calloc(1, byteCount) else { return -5 }

    let colorSpace = CGColorSpaceCreateDeviceRGB()
    let bitmapInfo = CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
    guard let ctx = CGContext(
        data: raw,
        width: w,
        height: h,
        bitsPerComponent: 8,
        bytesPerRow: w * 4,
        space: colorSpace,
        bitmapInfo: bitmapInfo
    ) else {
        free(raw)
        return -6
    }

    // Crisp white paper background
    ctx.setFillColor(red: 1.0, green: 1.0, blue: 1.0, alpha: 1.0)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    ctx.interpolationQuality = .high
    ctx.scaleBy(x: CGFloat(w) / pageW, y: CGFloat(h) / pageH)
    page.draw(with: .cropBox, to: ctx)

    outRgba?.pointee = raw.assumingMemoryBound(to: UInt8.self)
    outW?.pointee = UInt32(w)
    outH?.pointee = UInt32(h)
    return 0
}

@_cdecl("prev_macos_pdf_search")
public func prev_macos_pdf_search(
    _ pathPtr: UnsafePointer<UInt8>?,
    _ pathLen: Int,
    _ queryPtr: UnsafePointer<UInt8>?,
    _ queryLen: Int,
    _ outHits: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outHitsLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let path = rustString(pathPtr, pathLen), let query = rustString(queryPtr, queryLen), !query.isEmpty else {
        return -1
    }
    guard let doc = PdfCache.shared.get(path: path) else { return -2 }

    let selections = doc.findString(query, withOptions: [.caseInsensitive])
    var lines: [String] = []
    lines.reserveCapacity(min(selections.count, 500))
    for sel in selections.prefix(500) {
        guard let page = sel.pages.first else { continue }
        let pageIdx = doc.index(for: page)
        let box = page.bounds(for: .cropBox)
        guard box.width > 0 && box.height > 0 else { continue }
        let b = sel.bounds(for: page)
        // Normalize to 0..1 top-left coordinates matching rendered RGBA image
        let x0 = max(0.0, min(1.0, (b.minX - box.minX) / box.width))
        let x1 = max(0.0, min(1.0, (b.maxX - box.minX) / box.width))
        let y0 = max(0.0, min(1.0, 1.0 - (b.maxY - box.minY) / box.height))
        let y1 = max(0.0, min(1.0, 1.0 - (b.minY - box.minY) / box.height))
        let txt = (sel.string ?? query).replacingOccurrences(of: "\t", with: " ").replacingOccurrences(of: "\n", with: " ")
        lines.append(String(format: "%d\t%.5f\t%.5f\t%.5f\t%.5f\t%@", pageIdx, x0, y0, x1, y1, txt))
    }
    if let outHits = outHits, let outHitsLen = outHitsLen {
        let (p, l) = allocString(lines.joined(separator: "\n"))
        outHits.pointee = p
        outHitsLen.pointee = l
    }
    return 0
}

@_cdecl("prev_macos_pdf_page_text")
public func prev_macos_pdf_page_text(
    _ pathPtr: UnsafePointer<UInt8>?,
    _ pathLen: Int,
    _ pageIdx: Int,
    _ outText: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outTextLen: UnsafeMutablePointer<Int>?
) -> Int32 {
    guard let path = rustString(pathPtr, pathLen) else { return -1 }
    guard let doc = PdfCache.shared.get(path: path) else { return -2 }
    guard pageIdx >= 0 && pageIdx < doc.pageCount, let page = doc.page(at: pageIdx) else { return -3 }
    let txt = page.string ?? ""
    if let outText = outText, let outTextLen = outTextLen {
        let (p, l) = allocString(txt)
        outText.pointee = p
        outTextLen.pointee = l
    }
    return 0
}

@_cdecl("prev_macos_render_text")
public func prev_macos_render_text(
    _ textPtr: UnsafePointer<UInt8>?,
    _ textLen: Int,
    _ ptSize: Double,
    _ bold: Int32,
    _ fgRgba: UInt32,
    _ maxW: Int,
    _ outRgba: UnsafeMutablePointer<UnsafeMutablePointer<UInt8>?>?,
    _ outW: UnsafeMutablePointer<UInt32>?,
    _ outH: UnsafeMutablePointer<UInt32>?
) -> Int32 {
    guard let text = rustString(textPtr, textLen), !text.isEmpty else { return -1 }
    let font = bold != 0
        ? NSFont.systemFont(ofSize: CGFloat(ptSize), weight: .bold)
        : NSFont.systemFont(ofSize: CGFloat(ptSize), weight: .regular)
    let r = CGFloat((fgRgba >> 24) & 0xff) / 255.0
    let g = CGFloat((fgRgba >> 16) & 0xff) / 255.0
    let b = CGFloat((fgRgba >> 8) & 0xff) / 255.0
    let a = CGFloat(fgRgba & 0xff) / 255.0
    let color = NSColor(srgbRed: r, green: g, blue: b, alpha: a)

    let attrs: [NSAttributedString.Key: Any] = [
        .font: font,
        .foregroundColor: color,
    ]
    let attrStr = NSAttributedString(string: text, attributes: attrs)
    let framesetter = CTFramesetterCreateWithAttributedString(attrStr as CFAttributedString)
    let constraint = CGSize(width: maxW > 0 ? CGFloat(maxW) : CGFloat(4096), height: CGFloat(2048))
    let fit = CTFramesetterSuggestFrameSizeWithConstraints(framesetter, CFRange(location: 0, length: 0), nil, constraint, nil)
    let w = max(2, Int(ceil(fit.width)) + 4)
    let h = max(2, Int(ceil(fit.height)) + 4)
    let byteCount = w * h * 4
    guard let raw = calloc(1, byteCount) else { return -2 }

    let colorSpace = CGColorSpaceCreateDeviceRGB()
    let bitmapInfo = CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue
    guard let ctx = CGContext(
        data: raw,
        width: w,
        height: h,
        bitsPerComponent: 8,
        bytesPerRow: w * 4,
        space: colorSpace,
        bitmapInfo: bitmapInfo
    ) else {
        free(raw)
        return -3
    }
    ctx.setAllowsAntialiasing(true)
    ctx.setShouldAntialias(true)
    ctx.setAllowsFontSmoothing(true)
    let path = CGPath(rect: CGRect(x: 2, y: 2, width: CGFloat(w - 4), height: CGFloat(h - 4)), transform: nil)
    let frame = CTFramesetterCreateFrame(framesetter, CFRange(location: 0, length: 0), path, nil)
    CTFrameDraw(frame, ctx)

    // Unpremultiply alpha
    let px = raw.assumingMemoryBound(to: UInt8.self)
    var i = 0
    while i < byteCount {
        let al = Int(px[i + 3])
        if al > 0 && al < 255 {
            px[i]     = UInt8(min(255, (Int(px[i])     * 255 + al / 2) / al))
            px[i + 1] = UInt8(min(255, (Int(px[i + 1]) * 255 + al / 2) / al))
            px[i + 2] = UInt8(min(255, (Int(px[i + 2]) * 255 + al / 2) / al))
        }
        i += 4
    }

    outRgba?.pointee = px
    outW?.pointee = UInt32(w)
    outH?.pointee = UInt32(h)
    return 0
}
