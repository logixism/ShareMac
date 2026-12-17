import AppKit
import Vision

struct RecognitionResult {
    var text: String
    var codes: [String]

    var isEmpty: Bool { text.isEmpty && codes.isEmpty }
    /// What goes to the clipboard: recognized text, or barcode payloads when there is no text.
    var combined: String { text.isEmpty ? codes.joined(separator: "\n") : text }
}

/// On-device OCR and QR/barcode reading via Vision.
enum TextRecognition {
    static func recognize(_ image: CGImage, priority: TaskPriority = .userInitiated) async -> RecognitionResult {
        await Task.detached(priority: priority) {
            let textRequest = VNRecognizeTextRequest()
            textRequest.recognitionLevel = .accurate
            textRequest.usesLanguageCorrection = true
            textRequest.automaticallyDetectsLanguage = true
            let barcodeRequest = VNDetectBarcodesRequest()
            let handler = VNImageRequestHandler(cgImage: image, options: [:])
            do {
                try handler.perform([textRequest, barcodeRequest])
            } catch {
                NSLog("ShareMac: OCR failed: \(error)")
                return RecognitionResult(text: "", codes: [])
            }
            let lines = (textRequest.results ?? [])
                .sorted { a, b in
                    // Top-to-bottom, then left-to-right (Vision uses a bottom-left origin).
                    abs(a.boundingBox.midY - b.boundingBox.midY) > 0.01
                        ? a.boundingBox.midY > b.boundingBox.midY
                        : a.boundingBox.minX < b.boundingBox.minX
                }
                .compactMap { $0.topCandidates(1).first?.string }
            let codes = (barcodeRequest.results ?? []).compactMap(\.payloadStringValue)
            return RecognitionResult(text: lines.joined(separator: "\n"), codes: Array(NSOrderedSet(array: codes)) as? [String] ?? codes)
        }.value
    }
}
