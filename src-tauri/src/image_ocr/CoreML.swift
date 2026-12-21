import CoreML
import Foundation

@_cdecl("vpaste_coreml_supported")
func coreMLSupported() -> Bool {
    if #available(macOS 15, *) { return true }
    return false
}

@_cdecl("vpaste_coreml_load")
func coreMLLoad(_ path: UnsafePointer<CChar>) -> UnsafeMutableRawPointer? {
    autoreleasepool {
        do {
            let package = URL(fileURLWithPath: String(cString: path))
            let compiled = try MLModel.compileModel(at: package)
            defer { try? FileManager.default.removeItem(at: compiled) }
            let config = MLModelConfiguration()
            config.computeUnits = .cpuOnly
            let model = try MLModel(contentsOf: compiled, configuration: config)
            return Unmanaged.passRetained(model).toOpaque()
        } catch {
            return nil
        }
    }
}

@_cdecl("vpaste_coreml_release")
func coreMLRelease(_ handle: UnsafeMutableRawPointer) {
    Unmanaged<MLModel>.fromOpaque(handle).release()
}

@_cdecl("vpaste_coreml_predict")
func coreMLPredict(_ handle: UnsafeMutableRawPointer, _ input: UnsafePointer<Float>,
                   _ count: Int, _ output: UnsafeMutablePointer<Float>, _ capacity: Int) -> Bool {
    guard #available(macOS 15, *) else { return false }
    return autoreleasepool {
        do {
            let model = Unmanaged<MLModel>.fromOpaque(handle).takeUnretainedValue()
            guard let shape = model.modelDescription.inputDescriptionsByName["image"]?.multiArrayConstraint?.shape else { return false }
            let data = try MLMultiArray(shape: shape, dataType: .float32)
            guard data.count == count else { return false }
            data.dataPointer.copyMemory(from: input, byteCount: count * MemoryLayout<Float>.stride)
            let result = try model.prediction(from: MLDictionaryFeatureProvider(dictionary: ["image": data]))
            guard let key = result.featureNames.first, let values = result.featureValue(for: key)?.multiArrayValue,
                  values.count == capacity else { return false }
            let floats = try MLMultiArray(shape: values.shape, dataType: .float32)
            values.transfer(to: floats)
            output.update(from: floats.dataPointer.assumingMemoryBound(to: Float.self), count: capacity)
            return true
        } catch {
            return false
        }
    }
}
